//! Integration tests against a real PipeWire daemon — real filter-chain
//! modules, real LSP plugins, real audio samples — with no hardware and no
//! human listening.
//!
//! These are `#[ignore]`d so a bare `cargo test` never touches an audio graph.
//! Run them with `make test-audio`, which starts a private daemon (a null sink,
//! no session manager, its own socket) and points this process at it.
//!
//! The rig deliberately uses the engine's own building blocks — `LoadedModule`,
//! `LinkManager`, `MeterTap`, `params` — so a regression in any of them shows
//! up here as silence or a wrong level, exactly as a user would hear it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use lm_engine::filterchain::{bus_args, hardware_strip_args, virtual_strip_args, LoadedModule};
use lm_engine::links::LinkManager;
use lm_engine::meter::{MeterAccum, MeterTap};
use lm_engine::params;
use lm_engine::registry::{parse, GraphModel, PortDirection};
use lm_protocol::{BusState, EqParams, LimiterParams, StripKind, StripState};

use pipewire::context::ContextRc;
use pipewire::core::CoreRc;
use pipewire::main_loop::MainLoopRc;
use pipewire::node::Node;
use pipewire::properties::properties;
use pipewire::stream::{StreamFlags, StreamListener, StreamRc};
use pipewire::types::ObjectType;

const RATE: u32 = 48000;
const SINK: &str = "alsa_output.lm-test-sink";

/// Guard against ever running these against the user's live audio session,
/// where they would create real devices and rewire real links.
fn require_private_daemon() {
    assert_eq!(
        std::env::var("LM_TEST_DAEMON").ok().as_deref(),
        Some("1"),
        "audio tests must run against the private daemon — use `make test-audio`, \
         not a bare `cargo test -- --ignored`"
    );
}

struct State {
    // Keep short-lived links too. Serial numbers survive global ID reuse.
    seen_links: Vec<(u64, u64)>,
    seen_routes: Vec<(String, String)>,
    session_nodes_seen: usize,
    model: GraphModel,
    links: LinkManager,
    /// Node names we want proxies for, so params can be written to them.
    wanted: HashSet<String>,
    nodes: HashMap<String, Node>,
}

/// A PipeWire client with a graph model, a link reconciler, and whatever
/// modules/taps/streams a test has created. Everything lives on one main loop.
struct Rig {
    mainloop: MainLoopRc,
    context: ContextRc,
    core: CoreRc,
    state: Rc<RefCell<State>>,
    modules: Vec<LoadedModule>,
    taps: Vec<MeterTap>,
    tones: Vec<Tone>,
    /// The registry proxy must outlive its listener — dropping it silently
    /// unsubscribes and the graph model stays empty forever.
    _registry: pipewire::registry::RegistryRc,
    _reg_listener: pipewire::registry::Listener,
}

impl Rig {
    fn new() -> Self {
        require_private_daemon();
        pipewire::init();

        let mainloop = MainLoopRc::new(None).expect("main loop");
        let context = ContextRc::new(&mainloop, None).expect("context");
        let core = context.connect_rc(None).expect("connect to the test daemon");
        let registry = core.get_registry_rc().expect("registry");

        let state = Rc::new(RefCell::new(State {
            seen_links: vec![],
            seen_routes: vec![],
            session_nodes_seen: 0,
            model: GraphModel::default(),
            links: LinkManager::default(),
            wanted: HashSet::new(),
            nodes: HashMap::new(),
        }));

        // Mirror the engine: track globals, bind wanted control nodes, and
        // reconcile links whenever ports appear.
        let reg_listener = {
            let state = state.clone();
            let state_rm = state.clone();
            let core_cb = core.clone();
            let registry_weak = registry.downgrade();
            registry
                .add_listener_local()
                .global(move |global| {
                    let mut s = state.borrow_mut();
                    match global.type_ {
                        ObjectType::Node => {
                            let Some(props) = global.props else { return };
                            let Some(n) = parse::node(global.id, props) else { return };
                            let name = n.name.clone();
                            if name.starts_with("lm.session.") {
                                s.session_nodes_seen += 1;
                            }
                            s.model.nodes.insert(global.id, n);
                            if s.wanted.contains(&name) && !s.nodes.contains_key(&name) {
                                if let Some(registry) = registry_weak.upgrade() {
                                    if let Ok(node) = registry.bind::<Node, _>(global) {
                                        s.nodes.insert(name, node);
                                    }
                                }
                            }
                        }
                        ObjectType::Port => {
                            let Some(props) = global.props else { return };
                            if let Some(p) = parse::port(global.id, props) {
                                s.model.ports.insert(global.id, p);
                                let State { links, model, .. } = &mut *s;
                                links.reconcile(&core_cb, model);
                            }
                        }
                        ObjectType::Link => {
                            let Some(props) = global.props else { return };
                            if let Some(l) = parse::link(global.id, props) {
                                let serial = |id| s.model.nodes.get(&id).map(|node| node.serial);
                                if let (Some(out), Some(input)) = (serial(l.output_node), serial(l.input_node)) {
                                    s.seen_links.push((out, input));
                                    let from = s.model.nodes[&l.output_node].name.clone();
                                    let to = s.model.nodes[&l.input_node].name.clone();
                                    s.seen_routes.push((from, to));
                                }
                                s.model.links.insert(global.id, l);
                            }
                        }
                        _ => {}
                    }
                })
                .global_remove(move |id| {
                    let mut s = state_rm.borrow_mut();
                    if let Some(n) = s.model.nodes.get(&id) {
                        let name = n.name.clone();
                        s.nodes.remove(&name);
                    }
                    s.model.remove_global(id);
                    let State { links, model, .. } = &mut *s;
                    links.prune_dead(model);
                })
                .register()
        };

        let rig = Self {
            mainloop,
            context,
            core,
            state,
            modules: Vec::new(),
            taps: Vec::new(),
            tones: Vec::new(),
            _registry: registry,
            _reg_listener: reg_listener,
        };
        rig.settle(300); // initial enumeration
        rig
    }

    /// Run the loop for `ms`, letting globals arrive, links reconcile, and
    /// audio flow.
    fn settle(&self, ms: u64) {
        let ml = self.mainloop.clone();
        let timer = self.mainloop.loop_().add_timer(move |_| ml.quit());
        timer
            .update_timer(Some(Duration::from_millis(ms)), None)
            .into_result()
            .expect("arm timer");
        self.mainloop.run();
    }

    fn want_control(&mut self, node_name: &str) {
        self.state.borrow_mut().wanted.insert(node_name.to_string());
    }

    fn load(&mut self, args: &str) {
        let module = LoadedModule::load(&self.context, "libpipewire-module-filter-chain", args)
            .expect("filter-chain module must load (is lsp-plugins-lv2 installed?)");
        self.modules.push(module);
    }

    fn route(&mut self, from: &str, to: &str, on: bool) {
        let mut s = self.state.borrow_mut();
        s.links.set_route(from, to, on);
        let State { links, model, .. } = &mut *s;
        links.reconcile(&self.core, model);
    }

    fn route_pair(&mut self, from: &str, to: &str, pair: Option<(u32, u32)>, on: bool) {
        let mut s = self.state.borrow_mut();
        s.links.set_route_pair(from, to, pair, on);
        let State { links, model, .. } = &mut *s;
        links.reconcile(&self.core, model);
    }

    /// (out channel, in channel) for every link currently joining the nodes.
    fn linked_channel_pairs(&self, out_node: &str, in_node: &str) -> Vec<(String, String)> {
        let s = self.state.borrow();
        let (Some(o), Some(i)) =
            (s.model.node_by_name(out_node), s.model.node_by_name(in_node))
        else {
            return Vec::new();
        };
        let port = |id: u32| s.model.ports.get(&id).map(|p| p.channel.clone());
        let mut v: Vec<(String, String)> = s
            .model
            .links
            .values()
            .filter(|l| l.output_node == o.id && l.input_node == i.id)
            .filter_map(|l| Some((port(l.output_port)?, port(l.input_port)?)))
            .collect();
        v.sort();
        v
    }

    /// Tap `target`'s output. Returns the accumulator the meter drains.
    fn tap(&mut self, key: &str, target: &str) -> Arc<MeterAccum> {
        let tap = MeterTap::new(self.core.clone(), key).expect("meter tap");
        let accum = tap.accum.clone();
        let node_name = tap.node_name.clone();
        self.taps.push(tap);
        self.route(target, &node_name, true);
        accum
    }

    /// Like `tap`, with the band filters of the spectrum display running.
    fn tap_spectrum(&mut self, key: &str, target: &str) -> Arc<MeterAccum> {
        let on = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let tap = MeterTap::with_spectrum(self.core.clone(), key, on).expect("meter tap");
        let accum = tap.accum.clone();
        let node_name = tap.node_name.clone();
        self.taps.push(tap);
        self.route(target, &node_name, true);
        accum
    }

    fn source(&mut self, name: &str, freq: f32, amplitude: f32) {
        self.tones.push(Tone::with_class(
            self.core.clone(),
            name,
            freq,
            [amplitude; 2],
            "Audio/Source",
        ));
    }

    fn tone(&mut self, name: &str, freq: f32, amplitude: f32) {
        self.tones.push(Tone::new(self.core.clone(), name, freq, [amplitude; 2]));
    }

    fn set_props(&self, node_name: &str, bytes: &[u8]) {
        let s = self.state.borrow();
        let node = s
            .nodes
            .get(node_name)
            .unwrap_or_else(|| panic!("no proxy bound for {node_name}; call want_control first"));
        let pod = libspa::pod::Pod::from_bytes(bytes).expect("valid pod");
        node.set_param(libspa::param::ParamType::Props, 0, pod);
    }

    fn node_exists(&self, name: &str) -> bool {
        self.state.borrow().model.node_by_name(name).is_some()
    }

    fn node_media_class(&self, name: &str) -> Option<String> {
        self.state.borrow().model.node_by_name(name).map(|n| n.media_class.clone())
    }

    fn node_names_starting_with(&self, prefix: &str) -> Vec<String> {
        let mut v: Vec<String> = self
            .state
            .borrow()
            .model
            .nodes
            .values()
            .filter(|n| n.name.starts_with(prefix))
            .map(|n| n.name.clone())
            .collect();
        v.sort();
        v
    }

    /// How many links currently join these two nodes.
    fn link_count(&self, out_node: &str, in_node: &str) -> usize {
        let s = self.state.borrow();
        let (Some(o), Some(i)) =
            (s.model.node_by_name(out_node), s.model.node_by_name(in_node))
        else {
            return 0;
        };
        let outs: Vec<u32> = s.model.node_ports(o.id, PortDirection::Out).iter().map(|p| p.id).collect();
        let ins: Vec<u32> = s.model.node_ports(i.id, PortDirection::In).iter().map(|p| p.id).collect();
        s.model
            .links
            .values()
            .filter(|l| outs.contains(&l.output_port) && ins.contains(&l.input_port))
            .count()
    }

    /// Let audio flow, then read the meter. Drains once first so the reading
    /// covers only the measured window.
    fn measure(&self, accum: &MeterAccum, ms: u64) -> [f32; 4] {
        accum.drain();
        self.settle(ms);
        accum.drain()
    }
}

/// A sine generator: the signal under test.
struct Tone {
    _stream: StreamRc,
    _listener: StreamListener<f32>,
}

impl Tone {
    fn new(core: CoreRc, name: &str, freq: f32, amplitude: [f32; 2]) -> Self {
        Self::with_class(core, name, freq, amplitude, "Stream/Output/Audio")
    }

    fn with_class(core: CoreRc, name: &str, freq: f32, amplitude: [f32; 2], class: &str) -> Self {
        let props = properties! {
            "media.class" => class,
            *pipewire::keys::MEDIA_TYPE => "Audio",
            *pipewire::keys::MEDIA_CATEGORY => "Playback",
            *pipewire::keys::NODE_NAME => name,
            *pipewire::keys::NODE_AUTOCONNECT => "false",
            "node.virtual" => "true",
        };
        let stream = StreamRc::new(core, name, props).expect("tone stream");

        let step = 2.0 * std::f32::consts::PI * freq / RATE as f32;
        // user data = running phase, so the waveform is continuous across buffers
        let listener = stream
            .add_local_listener_with_user_data::<f32>(0.0)
            .process(move |stream, phase| {
                let Some(mut buffer) = stream.dequeue_buffer() else { return };
                let datas = buffer.datas_mut();
                let Some(data) = datas.first_mut() else { return };
                const STRIDE: usize = 8; // 2 channels * f32
                let Some(slice) = data.data() else { return };
                let frames = slice.len() / STRIDE;
                for f in 0..frames {
                    let v = phase.sin();
                    *phase += step;
                    if *phase > std::f32::consts::TAU {
                        *phase -= std::f32::consts::TAU;
                    }
                    slice[f * STRIDE..f * STRIDE + 4].copy_from_slice(&(v * amplitude[0]).to_ne_bytes());
                    slice[f * STRIDE + 4..f * STRIDE + 8].copy_from_slice(&(v * amplitude[1]).to_ne_bytes());
                }
                let chunk = data.chunk_mut();
                *chunk.offset_mut() = 0;
                *chunk.stride_mut() = STRIDE as i32;
                *chunk.size_mut() = (frames * STRIDE) as u32;
            })
            .register()
            .expect("tone listener");

        let mut info = libspa::param::audio::AudioInfoRaw::new();
        info.set_format(libspa::param::audio::AudioFormat::F32LE);
        info.set_rate(RATE);
        info.set_channels(2);
        let mut position = [0u32; libspa::sys::SPA_AUDIO_MAX_CHANNELS as usize];
        position[0] = libspa::sys::SPA_AUDIO_CHANNEL_FL;
        position[1] = libspa::sys::SPA_AUDIO_CHANNEL_FR;
        info.set_position(position);

        let obj = libspa::pod::Object {
            type_: libspa::utils::SpaTypes::ObjectParamFormat.as_raw(),
            id: libspa::param::ParamType::EnumFormat.as_raw(),
            properties: info.into(),
        };
        let bytes = libspa::pod::serialize::PodSerializer::serialize(
            std::io::Cursor::new(Vec::new()),
            &libspa::pod::Value::Object(obj),
        )
        .expect("serialize format")
        .0
        .into_inner();
        let mut params = [libspa::pod::Pod::from_bytes(&bytes).expect("format pod")];

        stream
            .connect(libspa::utils::Direction::Output, None, StreamFlags::MAP_BUFFERS, &mut params)
            .expect("connect tone");

        Self { _stream: stream, _listener: listener }
    }
}

// ---- helpers ---------------------------------------------------------------

fn strip(id: u32) -> StripState {
    let mut s = StripState {
        id,
        kind: StripKind::Virtual,
        label: format!("Test Strip {id}"),
        hw_key: None,
        channels: None,
        online: true,
        gain_db: 0.0,
        mute: false,
        solo: false,
        routes: Default::default(),
        gate: Default::default(),
        comp: Default::default(),
        denoise: Default::default(),
        stereo: Default::default(),
        eq: Default::default(),
    };
    s.gain_db = 0.0;
    s
}

fn bus_a1() -> BusState {
    BusState {
        id: lm_protocol::BusId::A1,
        label: "Test A1".into(),
        target_hw_key: Some(SINK.into()),
        channels: None,
        online: true,
        gain_db: 0.0,
        mute: false,
        limiter: LimiterParams::default(),
        eq: EqParams::default(),
    }
}

/// Put the DSP into a known, transparent state — the plugins' own defaults are
/// not necessarily unity gain.
fn make_transparent(rig: &Rig, control_node: &str) {
    rig.set_props(control_node, &params::filter_params(&[("gate:enabled", 0.0), ("comp:enabled", 0.0), ("eq:enabled", 0.0)]));
    rig.set_props(control_node, &params::channel_volumes(1.0));
    rig.set_props(control_node, &params::mute(false));
}

/// Requires the actual optional provider, never included in the default suite.
#[test]
#[ignore = "requires Werman 1.22 and private PipeWire"]
fn optional_stereo_voice_filter_loads_and_processes() {
    if std::env::var_os("LM_TEST_RNNOISE").is_none() {
        return;
    }
    use lm_engine::filterchain::{voice_controls, voice_strip_args};
    let p = lm_protocol::DenoiseParams { enabled: true, threshold_pct: 0, hold_ms: 842, ..Default::default() };
    let mut rig = Rig::new();
    let cap = "lm.strip.test.cap";
    rig.want_control(cap);
    rig.load(&voice_strip_args("lm.strip.test", "Voice", p).expect("missing test provider"));
    rig.settle(500);
    make_transparent(&rig, cap);
    rig.tone("lm.test.voice", 1000.0, 0.2);
    rig.settle(300);
    let output = rig.tap("voice", "lm.strip.test.out");
    rig.route("lm.test.voice", cap, true);
    rig.settle(500);
    assert_eq!(rig.link_count("lm.test.voice", cap), 2);
    // The model can suppress a steady tone completely. Compare with a
    // test-only dry reference in the same graph to prove signal continuity.
    rig.set_props(cap, &params::filter_params(&[("dn:Dry Mix", 1.0)]));
    rig.settle(400);
    let peak = rig.measure(&output, 500)[0];
    assert!(peak.is_finite() && peak > -24.0, "no dry reference: {peak}");
    rig.set_props(cap, &params::filter_params(&voice_controls(lm_protocol::DenoiseParams { threshold_pct: 99, ..p })));
    rig.settle(1200);
    let gated = rig.measure(&output, 500)[0];
    assert!(gated < peak - 10.0, "wet graph did not suppress the tone: {peak} -> {gated}");
}

#[test]
#[ignore = "requires the private daemon"]
fn stereo_balance_and_mono_apply_after_the_selected_channel_pair() {
    let mut rig = Rig::new();
    let cap = "lm.strip.stereo.cap";
    rig.want_control(cap);
    rig.load(&hardware_strip_args("lm.strip.stereo", "Stereo"));
    rig.tones.push(Tone::new(rig.core.clone(), "lm.test.left", 1000.0, [0.1, 0.0]));
    rig.settle(400);
    make_transparent(&rig, cap);
    let out = rig.tap("stereo", "lm.strip.stereo.out");
    rig.route("lm.test.left", cap, true);
    let measure = |mono, swap, balance| {
        let controls = lm_engine::filterchain::stereo_controls(lm_protocol::StereoParams { mono, swap, balance });
        rig.set_props(cap, &params::filter_params(&controls));
        rig.settle(300);
        rig.measure(&out, 400)
    };
    let [l, r, ..] = measure(false, false, 0);
    assert!(l > -25.0 && r < -70.0, "{l}, {r}");
    let [a, b, ..] = measure(false, true, 0);
    assert!(a < -70.0 && (b - l).abs() < 1.0);
    let [a, b, ..] = measure(true, false, 0);
    assert!((a - b).abs() < 0.2 && (l - a - 6.0).abs() < 1.0);
    let [a, b, ..] = measure(true, false, 100);
    assert!(a < -70.0 && (l - b - 6.0).abs() < 1.0);
}

/// Build the production signal path: tone -> strip (gate/comp/eq) -> A1
/// (limiter) -> null sink, with meter taps on the strip and bus outputs.
fn full_chain(amplitude: f32) -> (Rig, Arc<MeterAccum>, Arc<MeterAccum>, StripState, BusState) {
    let mut rig = Rig::new();
    let s = strip(1);
    let b = bus_a1();

    rig.want_control(&s.control_node());
    rig.want_control(&b.in_node());
    rig.load(&virtual_strip_args(&s.node_base(), &s.label, false));
    rig.load(&bus_args(&b.node_base(), &b.label, b.target_hw_key.as_deref()));
    rig.settle(400);

    rig.tone("lm.test.tone", 1000.0, amplitude);
    rig.settle(200);

    rig.route("lm.test.tone", &s.node_base(), true);
    rig.route(&s.out_node(), &b.in_node(), true);
    rig.route(&b.tap_node(), SINK, true);

    let strip_meter = rig.tap("test-strip", &s.out_node());
    let bus_meter = rig.tap("test-bus", &b.tap_node());
    rig.settle(500);

    make_transparent(&rig, &s.control_node());
    rig.set_props(&b.in_node(), &params::filter_params(&[("lim:enabled", 0.0), ("eq:enabled", 0.0)]));
    rig.set_props(&b.in_node(), &params::channel_volumes(1.0));
    rig.settle(300);

    (rig, strip_meter, bus_meter, s, b)
}

// ---- tests -----------------------------------------------------------------

/// The cleanliness invariant: every node we create must vanish with the module
/// that made it. A leak here means stale devices in the user's session.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn strip_module_appears_and_vanishes() {
    let mut rig = Rig::new();
    let s = strip(1);

    assert!(!rig.node_exists(&s.node_base()), "graph must start clean");

    rig.load(&virtual_strip_args(&s.node_base(), &s.label, false));
    rig.settle(400);

    assert!(rig.node_exists(&s.node_base()), "strip sink did not appear");
    assert!(rig.node_exists(&s.out_node()), "strip output did not appear");
    assert_eq!(
        rig.node_media_class(&s.node_base()).as_deref(),
        Some("Audio/Sink"),
        "apps must see the strip as a playback device"
    );

    rig.modules.clear(); // drop unloads the module
    rig.settle(400);

    assert_eq!(
        rig.node_names_starting_with("lm."),
        Vec::<String>::new(),
        "unloading must leave zero lm.* nodes behind"
    );
}

/// B buses are the virtual microphones other apps select.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn b_bus_appears_as_a_microphone() {
    let mut rig = Rig::new();
    let b = BusState {
        id: lm_protocol::BusId::B1,
        label: "Test B1".into(),
        target_hw_key: None,
        channels: None,
        online: true,
        gain_db: 0.0,
        mute: false,
        limiter: LimiterParams::default(),
        eq: EqParams::default(),
    };

    rig.load(&bus_args(&b.node_base(), &b.label, None));
    rig.settle(400);

    assert_eq!(
        rig.node_media_class(&b.node_base()).as_deref(),
        Some("Audio/Source"),
        "a B bus must be selectable as a microphone"
    );
    assert!(rig.node_exists(&b.in_node()), "bus mix input did not appear");
}

/// Toggling a route must create and destroy real links, not just bookkeeping.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn routing_matrix_creates_and_destroys_links() {
    let mut rig = Rig::new();
    let s = strip(1);
    let b = bus_a1();

    rig.load(&virtual_strip_args(&s.node_base(), &s.label, false));
    rig.load(&bus_args(&b.node_base(), &b.label, b.target_hw_key.as_deref()));
    rig.settle(500);

    assert_eq!(rig.link_count(&s.out_node(), &b.in_node()), 0, "no links before routing");

    rig.route(&s.out_node(), &b.in_node(), true);
    rig.settle(400);
    assert_eq!(
        rig.link_count(&s.out_node(), &b.in_node()),
        2,
        "a stereo route is exactly two links: FL->FL and FR->FR"
    );

    rig.route(&s.out_node(), &b.in_node(), false);
    rig.settle(400);
    assert_eq!(rig.link_count(&s.out_node(), &b.in_node()), 0, "route off must tear the links down");
}

/// The end-to-end proof: a known sine played into a strip comes out of the bus
/// at the level it went in, having passed through both LSP filter chains.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn tone_travels_the_full_chain_at_the_expected_level() {
    // -6 dBFS peak, -9 dBFS RMS for a sine.
    let (rig, strip_meter, bus_meter, _s, _b) = full_chain(0.5);

    let [strip_peak, _, strip_rms, _] = rig.measure(&strip_meter, 500);
    assert!(
        (strip_peak - -6.02).abs() < 1.5,
        "strip peak {strip_peak} dBFS, expected about -6; is audio reaching the strip at all?"
    );
    assert!((strip_rms - -9.03).abs() < 1.5, "strip rms {strip_rms} dBFS, expected about -9");

    let [bus_peak, _, bus_rms, _] = rig.measure(&bus_meter, 500);
    assert!(
        (bus_peak - -6.02).abs() < 1.5,
        "bus peak {bus_peak} dBFS, expected about -6; the routing matrix or limiter changed the level"
    );
    assert!((bus_rms - -9.03).abs() < 1.5, "bus rms {bus_rms} dBFS, expected about -9");
}

/// The spectrum must show the audio that is there: a 1 kHz tone peaks in the
/// 1.25 kHz band and barely reaches the ones at the ends.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn spectrum_shows_the_tone_in_its_band() {
    let (mut rig, _strip_meter, _bus_meter, s, _b) = full_chain(0.5);
    let accum = rig.tap_spectrum("test-spectrum", &s.out_node());
    rig.settle(400);
    accum.drain_bands();
    rig.settle(400);
    let bands = accum.drain_bands();
    let loudest = (0..bands.len()).max_by_key(|&i| bands[i]).unwrap();
    assert_eq!(lm_protocol::SPECTRUM_BANDS[loudest], 1250.0, "{bands:?}");
    assert!((-14..=-8).contains(&bands[loudest]), "tone at -9 dBFS RMS, got {bands:?}");
    assert!(bands[0] < -35 && bands[10] < -35, "{bands:?}");
}

/// Volume is applied as a Props pod carrying *linear* gain. If `db_to_linear`
/// were wrong — or the pod went to the wrong node — the level would not move
/// by the amount asked for.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn strip_gain_moves_the_metered_level_by_the_requested_db() {
    let (rig, _strip_meter, bus_meter, s, _b) = full_chain(0.5);

    let before = rig.measure(&bus_meter, 500)[0];
    assert!(before > -20.0, "no signal to attenuate (peak {before} dBFS)");

    rig.set_props(&s.control_node(), &params::channel_volumes(params::db_to_linear(-12.0)));
    rig.settle(300);

    let after = rig.measure(&bus_meter, 500)[0];
    let delta = before - after;
    assert!(
        (delta - 12.0).abs() < 1.5,
        "asked for -12 dB, meter moved {delta:.2} dB ({before:.2} -> {after:.2})"
    );
}

/// Mute must actually silence the audio, not just grey out a button.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn mute_silences_the_strip() {
    let (rig, _strip_meter, bus_meter, s, _b) = full_chain(0.5);

    let before = rig.measure(&bus_meter, 400)[0];
    assert!(before > -20.0, "no signal to mute (peak {before} dBFS)");

    rig.set_props(&s.control_node(), &params::mute(true));
    rig.settle(300);
    let muted = rig.measure(&bus_meter, 400)[0];
    assert!(muted < -60.0, "muted strip still metering {muted} dBFS");

    rig.set_props(&s.control_node(), &params::mute(false));
    rig.settle(300);
    let unmuted = rig.measure(&bus_meter, 400)[0];
    assert!(unmuted > -20.0, "unmute did not restore audio (peak {unmuted} dBFS)");
}

/// The gate threshold is written as linear gain. A gate set well above the
/// signal must close; set well below, it must pass. This is the DSP-control
/// path end to end: dB -> linear -> Props -> LSP control port -> audible.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn gate_threshold_opens_and_closes_the_signal() {
    let (rig, _strip_meter, bus_meter, s, _b) = full_chain(0.5); // -6 dBFS

    // Threshold far above the signal: the gate should shut it out.
    rig.set_props(
        &s.control_node(),
        &params::filter_params(&[
            ("gate:enabled", 1.0),
            ("gate:gt", params::db_to_linear(-1.0)),
            ("gate:at", 1.0),
            ("gate:rt", 10.0),
            ("gate:hold", 0.0),
        ]),
    );
    rig.settle(400);
    let closed = rig.measure(&bus_meter, 500)[0];

    // Threshold far below the signal: it should pass again.
    rig.set_props(
        &s.control_node(),
        &params::filter_params(&[("gate:gt", params::db_to_linear(-60.0))]),
    );
    rig.settle(400);
    let open = rig.measure(&bus_meter, 500)[0];

    assert!(
        open - closed > 12.0,
        "gate made little difference: closed {closed:.1} dBFS vs open {open:.1} dBFS"
    );
    assert!(open > -20.0, "gate never reopened (peak {open} dBFS)");
}

/// The EQ is the 16-band LSP plugin: a peak in a high panel slot and a color
/// band in the last slots must both reach the audio. A wrong plugin URI or
/// port name is silent everywhere else.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn eq_bands_in_every_slot_range_shape_the_signal() {
    use lm_protocol::{EqBand, EqBandKind, MAX_EQ_BANDS};
    let (rig, strip_meter, _bus_meter, s, _b) = full_chain(0.125); // -18 dBFS, 1 kHz
    let flat = rig.measure(&strip_meter, 400)[0];

    let flat_band = EqBand { slope: 0, kind: EqBandKind::Peak, freq_hz: 5000.0, gain_db: 0.0, q: 1.0 };
    let mut eq = EqParams { enabled: true, bands: vec![flat_band; MAX_EQ_BANDS], color: EqParams::color_defaults().to_vec() };
    eq.bands[MAX_EQ_BANDS - 1] = EqBand { slope: 0, kind: EqBandKind::Peak, freq_hz: 1000.0, gain_db: 12.0, q: 1.0 };
    let pairs = params::eq_pairs(&eq);
    let borrowed: Vec<(&str, f32)> = pairs.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    rig.set_props(&s.control_node(), &params::filter_params(&borrowed));
    rig.settle(400);
    let boosted = rig.measure(&strip_meter, 400)[0];
    assert!((boosted - flat - 12.0).abs() < 2.0, "slot {} peak: {flat:.1} -> {boosted:.1} dBFS", MAX_EQ_BANDS - 1);

    // Same boost moved to a color slot (last plugin band), panel slot off.
    eq.bands.pop();
    eq.color[3] = EqBand { slope: 0, kind: EqBandKind::Peak, freq_hz: 1000.0, gain_db: 12.0, q: 1.0 };
    let pairs = params::eq_pairs(&eq);
    let borrowed: Vec<(&str, f32)> = pairs.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    rig.set_props(&s.control_node(), &params::filter_params(&borrowed));
    rig.settle(400);
    let color = rig.measure(&strip_meter, 400)[0];
    assert!((color - flat - 12.0).abs() < 2.0, "color slot peak: {flat:.1} -> {color:.1} dBFS");

    // A low cut at 8 kHz takes a 1 kHz tone far down.
    eq.color = EqParams::color_defaults().to_vec();
    eq.bands = vec![EqBand { slope: 0, kind: EqBandKind::LowCut, freq_hz: 8000.0, gain_db: 0.0, q: 0.7 }];
    let pairs = params::eq_pairs(&eq);
    let borrowed: Vec<(&str, f32)> = pairs.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    rig.set_props(&s.control_node(), &params::filter_params(&borrowed));
    rig.settle(400);
    let cut = rig.measure(&strip_meter, 400)[0];
    assert!(flat - cut > 20.0, "low cut barely changed the level: {flat:.1} -> {cut:.1} dBFS");

    for (kind, freq_hz, expected) in [
        (EqBandKind::Notch, 1000., 20.0..100.0),
        (EqBandKind::BandPass, 1000., -1.5..1.5),
        // Four octaves wide, with the upper edge at 400 Hz.
        (EqBandKind::BandPass, 100., 6.5..10.5),
    ] {
        eq.bands = vec![EqBand { slope: 0, kind, freq_hz, gain_db: 6.0, q: 1.0 }];
        let pairs = params::eq_pairs(&eq);
        let values: Vec<_> = pairs.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        rig.set_props(&s.control_node(), &params::filter_params(&values));
        rig.settle(400);
        let level = rig.measure(&strip_meter, 400)[0];
        let delta = flat - level;
        assert!(expected.contains(&delta), "{kind:?} at {freq_hz}: {delta:.2} dB loss");
    }
}

/// An A bus's output EQ shapes what reaches the speakers — and only there:
/// the strip feeding it (and so every other bus, the virtual mics included)
/// is unchanged.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn a_bus_eq_changes_the_bus_but_not_the_strip() {
    use lm_protocol::{EqBand, EqBandKind};
    let (rig, strip_meter, bus_meter, _s, b) = full_chain(0.125); // -18 dBFS, 1 kHz
    let strip_flat = rig.measure(&strip_meter, 400)[0];
    let bus_flat = rig.measure(&bus_meter, 400)[0];

    let mut bus = b.clone();
    bus.eq = EqParams {
        enabled: true,
        bands: vec![EqBand { slope: 0, kind: EqBandKind::Peak, freq_hz: 1000.0, gain_db: 6.0, q: 1.0 }],
        color: EqParams::color_defaults().to_vec(),
    };
    let pairs = params::eq_pairs(&bus.eq);
    let borrowed: Vec<(&str, f32)> = pairs.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    rig.set_props(&bus.in_node(), &params::filter_params(&borrowed));
    rig.settle(400);

    let bus_eq = rig.measure(&bus_meter, 400)[0];
    let strip_after = rig.measure(&strip_meter, 400)[0];
    assert!((bus_eq - bus_flat - 6.0).abs() < 1.5, "bus EQ +6 dB: {bus_flat:.1} -> {bus_eq:.1} dBFS");
    assert!((strip_after - strip_flat).abs() < 0.3, "bus EQ leaked into the strip: {strip_flat:.1} -> {strip_after:.1} dBFS");
}

/// The bus limiter: below its threshold it must not change the level (LSP's
/// "gain boost" adds the threshold back, its automatic level regulation (ALR)
/// pulls a -6 dBFS signal down ~3 dB under a -1 dB threshold — both off);
/// above it, it holds the peak at the threshold; switched off, it does nothing.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn bus_limiter_is_transparent_below_limits_above_and_off_when_disabled() {
    let (rig, _strip_meter, bus_meter, _s, b) = full_chain(0.5); // -6 dBFS
    let set = |enabled: f32, gain: f32| {
        rig.set_props(
            &b.in_node(),
            &params::filter_params(&[
                ("lim:enabled", enabled),
                ("lim:boost", 0.0),
                ("lim:alr", 0.0),
                ("lim:th", params::db_to_linear(-1.0)),
                ("lim:rt", 50.0),
            ]),
        );
        rig.set_props(&b.in_node(), &params::channel_volumes(gain));
        rig.settle(500);
    };

    set(1.0, 1.0);
    let below = rig.measure(&bus_meter, 500)[0];
    assert!((below + 6.02).abs() < 0.5, "limiter below threshold changed the level: {below:.2} dBFS (boost still on?)");

    set(1.0, params::db_to_linear(12.0)); // +6 dBFS into a -1 dB limiter
    let limited = rig.measure(&bus_meter, 500)[0];
    assert!(limited < -0.5 && limited > -3.0, "limiter did not hold -1 dBFS: {limited:.2} dBFS");

    set(0.0, params::db_to_linear(3.0)); // -3 dBFS, limiter off
    let off = rig.measure(&bus_meter, 500)[0];
    assert!((off + 3.0).abs() < 0.5, "disabled limiter still acts: {off:.2} dBFS");
}


/// REGRESSION: a hardware strip must capture the *selected* channel pair, not
/// always the device's first two channels. The capture stream is targetless
/// and the engine links device -> `.cap` with the pair; a `target.object`
/// left to the session manager would always link AUX0/AUX1 and the mic would
/// be heard on every selection.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn hardware_strip_captures_the_selected_channel_pair() {
    let mut rig = Rig::new();

    // A 4-channel virtual device with Pro Audio-style AUX ports, standing in
    // for a multi-channel interface: a null sink with its monitor ports on the
    // same node (no session manager in the test daemon to make a `.monitor`).
    // Created via the adapter factory, like the daemon's own test sink.
    let _src4 = rig
        .core
        .create_object::<Node>(
            "adapter",
            &properties! {
                "factory.name" => "support.null-audio-sink",
                "node.name" => "lm.test.src4",
                "media.class" => "Audio/Sink",
                "audio.position" => "AUX0,AUX1,AUX2,AUX3",
                // Die with this test's proxy; tests share one daemon and a
                // lingering lm.* node would trip the cleanliness invariant.
                "object.linger" => "false",
                "adapter.auto-port-config" => "{ mode = dsp, monitor = true, control = false, position = preserve }",
            },
        )
        .expect("4-channel test device");
    rig.settle(400);
    // The device's output side (what a capture strip links from).
    let src = "lm.test.src4";
    assert!(!rig.state.borrow().model.node_ports(
        rig.state.borrow().model.node_by_name(src).unwrap().id,
        PortDirection::Out,
    ).is_empty(), "4-channel device must expose AUX output ports");

    // Hardware strip: targetless capture node, engine links the source to it.
    rig.want_control("lm.strip.hw1.cap");
    rig.load(&hardware_strip_args("lm.strip.hw1", "Mic"));
    rig.settle(400);
    let cap = "lm.strip.hw1.cap";
    assert!(rig.node_exists(cap), "capture node must exist");
    make_transparent(&rig, cap);

    // A stereo tone into the sink lands on its first pair (AUX0/AUX1).
    rig.tone("lm.test.tone", 1000.0, 0.5);
    rig.route("lm.test.tone", "lm.test.src4", true);
    let out = rig.tap("hw1", "lm.strip.hw1.out");
    rig.settle(400);

    // Default pair: AUX0/AUX1 -> cap FL/FR, tone is audible on the strip.
    rig.route_pair(src, cap, None, true);
    rig.settle(400);
    assert_eq!(
        rig.linked_channel_pairs(src, cap),
        vec![("AUX0".into(), "FL".into()), ("AUX1".into(), "FR".into())]
    );
    let [peak, ..] = rig.measure(&out, 500);
    assert!(peak > -20.0, "default pair should carry the tone (peak {peak} dBFS)");

    // Select channels 3-4 (AUX2/AUX3): the tone is on AUX0/AUX1, so the strip
    // must go silent — and the links must have moved to AUX2/AUX3.
    rig.route_pair(src, cap, None, false);
    rig.route_pair(src, cap, Some((2, 3)), true);
    rig.settle(400);
    assert_eq!(
        rig.linked_channel_pairs(src, cap),
        vec![("AUX2".into(), "FL".into()), ("AUX3".into(), "FR".into())]
    );
    let [peak, ..] = rig.measure(&out, 500);
    assert!(peak < -60.0, "selected pair AUX2/AUX3 should be silent (peak {peak} dBFS)");

    // Back to channels 1-2: the tone is audible again.
    rig.route_pair(src, cap, Some((2, 3)), false);
    rig.route_pair(src, cap, Some((0, 1)), true);
    rig.settle(400);
    assert_eq!(
        rig.linked_channel_pairs(src, cap),
        vec![("AUX0".into(), "FL".into()), ("AUX1".into(), "FR".into())]
    );
    let [peak, ..] = rig.measure(&out, 500);
    assert!(peak > -20.0, "pair AUX0/AUX1 should carry the tone again (peak {peak} dBFS)");
}

// ---- the whole engine --------------------------------------------------------

/// The real engine thread, started on whatever is in the (temporary) config dir.
struct RunningEngine {
    handle: lm_engine::engine::EngineHandle,
    state: lm_protocol::AppState,
}

impl RunningEngine {
    fn start() -> Self {
        require_private_daemon();
        let handle = lm_engine::engine::spawn();
        let mut e = Self { handle, state: Default::default() };
        e.wait("the first state", |s| !s.strips.is_empty());
        e
    }

    /// Follow the engine's states until `ok`, for at most 5 s.
    fn wait(&mut self, what: &str, ok: impl Fn(&lm_protocol::AppState) -> bool) {
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !ok(&self.state) {
            let left = until.saturating_duration_since(std::time::Instant::now());
            match self.handle.evt_rx.recv_timeout(left) {
                Ok(lm_protocol::EngineEvent::State(s)) => self.state = *s,
                Ok(_) => {}
                Err(_) => panic!("timed out waiting for {what}"),
            }
        }
    }

    fn send(&self, cmd: lm_protocol::EngineCommand) {
        assert!(self.handle.cmd_tx.send(cmd).is_ok(), "engine is gone");
    }

    /// Shut down and wait for the thread to end (its event channel closes).
    fn stop(self) {
        self.send(lm_protocol::EngineCommand::Shutdown);
        while self.handle.evt_rx.recv_timeout(Duration::from_secs(5)).is_ok() {}
    }
}

/// Start from an empty config dir (the harness's temporary one).
fn clear_config() -> std::path::PathBuf {
    require_private_daemon();
    let dir = lm_engine::persist::config_dir();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("profiles")).unwrap();
    dir
}

fn test_sink(rig: &Rig, name: &str, position: &str) -> Node {
    sink_with_ports(rig, name, position, false)
}

fn sink_with_ports(rig: &Rig, name: &str, position: &str, monitor: bool) -> Node {
    let config =
        format!("{{ mode = dsp, monitor = {monitor}, control = false, position = preserve }}");
    rig.core
        .create_object::<Node>(
            "adapter",
            &properties! {
                "factory.name" => "support.null-audio-sink",
                "node.name" => name,
                "media.class" => "Audio/Sink",
                "audio.position" => position,
                "object.linger" => "false",
                "adapter.auto-port-config" => config.as_str(),
            },
        )
        .expect("test sink")
}

/// REGRESSION: with the last profile unreadable, the engine built a default
/// mixer and saved it over a perfectly good "Default" profile.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn a_damaged_profile_does_not_cost_the_default_one() {
    let dir = clear_config();
    let mut kept = strip(7);
    kept.label = "Keep me".into();
    let good = lm_engine::persist::Profile {
        studio: Default::default(),
        apps: Default::default(),
        take_default_output: false,
        volume_device: None,
        strips: vec![kept],
        buses: vec![bus_a1()],
    };
    lm_engine::persist::save_profile("Default", &good).unwrap();
    std::fs::write(dir.join("profiles/TV.toml"), "strips = 5").unwrap();
    std::fs::write(dir.join("config.toml"), "last_profile = \"TV\"\n").unwrap();

    let e = RunningEngine::start();
    assert_eq!(e.state.profile_name, "Default");
    assert_eq!(e.state.strips[0].label, "Keep me");
    e.stop();
    assert_eq!(std::fs::read_to_string(dir.join("profiles/TV.toml.damaged")).unwrap(), "strips = 5");
}

/// REGRESSION: the first start built its mixer before the session's default
/// devices were known and played to an arbitrary output.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn the_first_start_plays_to_the_default_output() {
    clear_config();
    let rig = Rig::new();
    // Several others, so that picking the default by chance is unlikely.
    let _sinks: Vec<Node> =
        (0..8).map(|i| test_sink(&rig, &format!("alsa_output.lm-other-{i}.stereo"), "FL,FR")).collect();
    rig.settle(400);

    let e = RunningEngine::start();
    // The harness's daemon names it in the "default" metadata.
    assert_eq!(e.state.buses[0].target_hw_key.as_deref(), Some(SINK));
    // No default playback source, including Chat, should feed a virtual mic.
    let chat = e.state.strips.iter().find(|s| s.label == "Chat").unwrap();
    assert_eq!(chat.routes.get(&lm_protocol::BusId::A1), Some(&true));
    for s in e.state.strips.iter().filter(|s| s.kind == StripKind::Virtual) {
        assert!(s.routes.iter().all(|(bus, on)| bus.is_hardware() || !*on));
    }
    // A deliberate send survives saving and reloading.
    let id = chat.id;
    e.send(lm_protocol::EngineCommand::SetRoute {
        strip: id,
        bus: lm_protocol::BusId::B1,
        on: true,
    });
    e.stop();
    let e = RunningEngine::start();
    assert!(e.state.strips.iter().find(|s| s.id == id).unwrap().routes[&lm_protocol::BusId::B1]);
    e.stop();
}

/// REGRESSIONS: compressor / gate / limiter changes were never auto-saved,
/// and a bus played nothing to a mono output.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn dynamics_are_saved_and_a_mono_output_gets_both_sides() {
    use lm_protocol::{CompParams, EngineCommand};
    clear_config();
    let rig = Rig::new();
    let mono = "alsa_output.lm-mono.mono";
    let _sink = test_sink(&rig, mono, "MONO");
    rig.settle(300);

    let mut e = RunningEngine::start();
    let (id, bus) = (e.state.strips[0].id, e.state.buses[0].clone());
    e.send(EngineCommand::SetBusTarget { bus: bus.id, hw_key: mono.into(), channels: None });
    e.wait("the mono target", |s| s.buses[0].target_hw_key.as_deref() == Some(mono));
    rig.settle(800);
    assert_eq!(rig.link_count(&bus.tap_node(), mono), 2);

    let comp = CompParams { enabled: true, threshold_db: -33.0, ..Default::default() };
    e.send(EngineCommand::SetCompParams { strip: id, params: comp });
    rig.settle(5600); // the auto-save timer runs every 5 s
    let saved = lm_engine::persist::load_profile(&e.state.profile_name).expect("saved profile");
    assert_eq!(saved.strips[0].comp, comp);
    e.stop();
}

/// A second daemon that a test can kill, on its own socket. While it exists,
/// everything in this process connects to it.
struct RestartableDaemon {
    child: Option<std::process::Child>,
    previous_remote: Option<std::ffi::OsString>,
}

impl RestartableDaemon {
    const NAME: &'static str = "lm-test-restart";

    fn new() -> Self {
        require_private_daemon();
        let previous_remote = std::env::var_os("PIPEWIRE_REMOTE");
        std::env::set_var("PIPEWIRE_REMOTE", Self::NAME);
        Self { child: None, previous_remote }
    }

    fn start(&mut self) {
        let socket = std::path::Path::new(&std::env::var_os("XDG_RUNTIME_DIR").unwrap()).join(Self::NAME);
        let child = std::process::Command::new("pipewire")
            .env("PIPEWIRE_CORE", Self::NAME)
            .env_remove("PIPEWIRE_REMOTE")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("start pipewire");
        self.child = Some(child);
        for _ in 0..100 {
            if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the second daemon did not start");
    }

    /// Killed hard, as in a crash.
    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for RestartableDaemon {
    fn drop(&mut self) {
        self.kill();
        match &self.previous_remote {
            Some(v) => std::env::set_var("PIPEWIRE_REMOTE", v),
            None => std::env::remove_var("PIPEWIRE_REMOTE"),
        }
    }
}

/// `pw-metadata 0|<id> <key>` against the daemon in use.
fn metadata(id: u32, key: &str) -> String {
    let out = std::process::Command::new("pw-metadata")
        .args([&id.to_string(), key])
        .output()
        .expect("pw-metadata");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// REGRESSION: programs come back before our devices after a PipeWire restart,
/// so one that had been put on another strip ended up on the default device.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn programs_return_to_their_strip_after_a_restart() {
    clear_config();
    let mut daemon = RestartableDaemon::new();
    daemon.start();
    let mut e = RunningEngine::start();
    let all_online = |s: &lm_protocol::AppState| s.strips.iter().all(|x| x.online) && s.buses.iter().all(|x| x.online);
    e.wait("the mixer", all_online);
    let second = e.state.strips.iter().filter(|s| s.kind == StripKind::Virtual).nth(1).unwrap().node_base();

    let mut rig = Rig::new();
    rig.tone("browser", 440.0, 0.1);
    rig.tone("elsewhere", 440.0, 0.1);
    rig.settle(400);
    rig.route("browser", &second, true);
    rig.route("elsewhere", SINK, true);
    rig.settle(400);
    assert_eq!(rig.link_count("browser", &second), 2);
    // The program goes first, like one that plays through pipewire-pulse.
    drop(rig);
    std::thread::sleep(Duration::from_millis(300));

    daemon.kill();
    e.wait("everything offline", |s| s.devices.is_empty());
    daemon.start();
    let mut rig = Rig::new();
    rig.tone("browser", 440.0, 0.1);
    rig.tone("elsewhere", 440.0, 0.1);
    e.wait("the mixer to come back", all_online);
    rig.settle(800);

    let (id, other, serial) = {
        let s = rig.state.borrow();
        let node = |n: &str| s.model.node_by_name(n).unwrap().clone();
        (node("browser").id, node("elsewhere").id, node(&second).serial)
    };
    let target = metadata(id, "target.object");
    assert!(target.contains(&format!("value:'{serial}'")), "not sent back to {second}: {target}");
    let target = metadata(other, "target.object");
    assert!(!target.contains("value:"), "a stream that was not ours was moved: {target}");
    e.stop();
}

/// The engine survives PipeWire restarts: it is there before PipeWire is, comes
/// back with the mixer as it was, and applies what was changed in between.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn the_mixer_comes_back_after_pipewire_restarts() {
    use lm_protocol::{EngineCommand, Target};
    let dir = clear_config();
    let mut daemon = RestartableDaemon::new();

    // Started without PipeWire: waits for it.
    let handle = lm_engine::engine::spawn();
    let mut e = RunningEngine { handle, state: Default::default() };
    std::thread::sleep(Duration::from_millis(300));
    let path = dir.join("disconnected.wav");
    let (reply, result) = std::sync::mpsc::channel();
    e.send(EngineCommand::StartRecording {
        profile: "Default".into(),
        generation: 0,
        buses: vec![lm_protocol::BusId::A1],
        gain: 0,
        path: path.clone(),
        reply,
    });
    assert!(result.recv_timeout(Duration::from_secs(3)).unwrap().unwrap_err().contains("disconnected"));
    daemon.start();
    let all_online = |s: &lm_protocol::AppState| {
        !s.strips.is_empty() && s.strips.iter().all(|x| x.online) && s.buses.iter().all(|x| x.online)
    };
    e.wait("the first connection", all_online);
    assert!(e.state.recording.is_none() && !path.exists());

    let strip = e.state.strips[0].clone();
    let target = Target::Strip { strip: strip.id };
    e.send(EngineCommand::SetDefaultOutput { on: true });
    // Solo is never written to the profile, so only the running state has it.
    e.send(EngineCommand::SetSolo { strip: strip.id, solo: true });
    e.wait("solo", |s| s.strips[0].solo && s.take_default_output);

    for round in 0..3 {
        let output = dir.join(format!("lost{round}.wav"));
        std::thread::sleep(Duration::from_millis(800));
        e.snapshot();
        let (reply, rx) = std::sync::mpsc::channel();
        let bus = e.state.buses[0].id;
        e.send(EngineCommand::StartRecording {
            profile: e.state.profile_name.clone(),
            generation: e.state.studio.generation,
            buses: vec![bus],
            gain: 0,
            path: output.clone(),
            reply,
        });
        rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
        e.wait("active recording", |s| s.recording == Some(bus));
        std::thread::sleep(Duration::from_millis(900));
        daemon.kill();
        e.wait("everything offline", |s| {
            s.devices.is_empty() && s.strips.iter().all(|x| !x.online) && s.buses.iter().all(|x| !x.online)
        });
        assert!(e.state.recording.is_none());
        assert_eq!(e.state.recording_message.as_deref(), Some("WAV saved"));
        let bytes = std::fs::read(&output).unwrap();
        assert!(bytes.len() > 44);
        let n = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize;
        assert_eq!(n, bytes.len() - 44);
        assert_eq!(n % 4, 0);
        eprintln!(
            "round {round} bus {bus:?}, file {} bytes, {n} PCM bytes finalized before reconnect",
            bytes.len()
        );
        let mute = round % 2 == 0;
        e.send(EngineCommand::SetMute { target, mute });
        std::thread::sleep(Duration::from_millis(1200)); // at least one failed attempt
        daemon.start();
        e.wait("the mixer to come back", |s| all_online(s) && s.strips[0].mute == mute);
        assert!(e.state.recording.is_none()); assert_eq!(std::fs::metadata(&output).unwrap().len(), bytes.len() as u64);
        assert!(e.state.strips[0].solo, "the running mixer was replaced by the saved one");
        assert!(e.state.take_default_output);

        // Not just the state: the nodes, the links and the default device.
        let rig = Rig::new();
        rig.settle(800);
        let bus = &e.state.buses[0];
        assert_eq!(rig.link_count(&strip.out_node(), &bus.in_node()), 2);
        assert_eq!(rig.link_count(&bus.tap_node(), SINK), 2);
        let copies = rig.node_names_starting_with(&strip.node_base()).iter().filter(|n| **n == strip.node_base()).count();
        assert_eq!(copies, 1);
        let text = metadata(0, "default.configured.audio.sink");
        assert!(text.contains(&strip.node_base()), "default output not taken again: {text}");
    }

    // Quitting while PipeWire is away must work, too.
    daemon.kill();
    e.wait("everything offline", |s| s.devices.is_empty());
    let started = std::time::Instant::now();
    e.stop();
    assert!(started.elapsed() < Duration::from_secs(1), "shutdown hung without PipeWire");
}

/// A remembered app is told where to play through the session manager's
/// metadata: when the rule is set, and again after the mixer comes back with
/// new sinks underneath it. The test daemon has no session manager to act on
/// it, so this watches what the engine writes.
#[test]
#[ignore = "requires a PipeWire daemon; run with `make test-audio`"]
fn remembered_apps_are_pointed_at_their_strip_even_after_a_restart() {
    use lm_engine::persist::{load_profile, save_profile, Profile};
    use lm_protocol::{EngineCommand, EngineEvent};
    use pipewire::metadata::Metadata;
    clear_config();

    let system = strip(2);
    save_profile(
        "Default",
        &Profile {
            studio: Default::default(),
            volume_device: None,
            take_default_output: false,
            strips: vec![system.clone()],
            buses: vec![bus_a1()],
            apps: Default::default(),
        },
    )
    .expect("write test profile");

    let mut rig = Rig::new();
    rig.tone("some-player", 440.0, 0.1);
    rig.settle(500);
    // Watch it the way the engine does, by binding it from the registry.
    // (subject, value) of every target.object write.
    let writes = Rc::new(RefCell::new(Vec::<(u32, String)>::new()));
    let watched = Rc::new(RefCell::new(Vec::new()));
    let registry = rig.core.get_registry_rc().expect("registry");
    let _watch = {
        let writes = writes.clone();
        let watched = watched.clone();
        let registry_weak = registry.downgrade();
        registry
            .add_listener_local()
            .global(move |global| {
                if global.type_ != ObjectType::Metadata
                    || global.props.and_then(|p| p.get("metadata.name")) != Some("default")
                {
                    return;
                }
                let Some(registry) = registry_weak.upgrade() else { return };
                let metadata: Metadata = registry.bind(global).expect("bind metadata");
                let writes = writes.clone();
                let listener = metadata
                    .add_listener_local()
                    .property(move |subject, key, _type, value| {
                        if key == Some("target.object") {
                            writes.borrow_mut().push((subject, value.unwrap_or_default().to_string()));
                        }
                        0
                    })
                    .register();
                watched.borrow_mut().push((metadata, listener));
            })
            .register()
    };
    rig.settle(500);
    let app_id = rig.state.borrow().model.node_by_name("some-player").expect("app stream").id;
    let sink_serial = |rig: &Rig| rig.state.borrow().model.node_by_name(&system.node_base()).expect("strip sink").serial;
    let last_write = || writes.borrow().iter().rev().find(|w| w.0 == app_id).map(|w| w.1.clone());

    let engine = lm_engine::engine::spawn();
    rig.settle(1500);
    assert_eq!(last_write(), None, "an app with no rule must be left alone");
    let apps = std::iter::from_fn(|| engine.evt_rx.try_recv().ok())
        .filter_map(|e| match e {
            EngineEvent::State(s) => Some(s.apps),
            _ => None,
        })
        .last()
        .expect("a snapshot");
    let name = apps.iter().find(|a| a.playing).expect("the app is listed").name.clone();

    let send = |c| assert!(engine.cmd_tx.send(c).is_ok(), "engine gone");
    send(EngineCommand::SetAppStrip { app: name.clone(), strip: Some(system.id) });
    rig.settle(800);
    let first = sink_serial(&rig);
    assert_eq!(last_write(), Some(first.to_string()));

    send(EngineCommand::Shutdown);
    rig.settle(800);
    let saved = load_profile("Default").expect("saved profile");
    assert_eq!(saved.apps.get(&name), Some(&system.id), "the rule was not saved");

    let engine = lm_engine::engine::spawn();
    rig.settle(1500);
    let second = sink_serial(&rig);
    assert_ne!(first, second, "the restarted mixer has a new sink");
    assert_eq!(last_write(), Some(second.to_string()));

    let send = |c| assert!(engine.cmd_tx.send(c).is_ok(), "engine gone");
    send(EngineCommand::SetAppStrip { app: name, strip: None });
    rig.settle(500);
    assert_eq!(last_write(), Some("-1".into()), "forgetting an app releases it");

    send(EngineCommand::Shutdown);
    rig.settle(300);
    clear_config();
}

/// Also run once with LINUXMEETER_RNNOISE_DIR pointing at an empty directory.
/// A requested provider that cannot load must never expose the unfiltered mic.
#[test]
#[ignore = "requires the private daemon"]
fn voice_switch_is_local_to_the_mic_and_never_falls_back() {
    use lm_protocol::{DenoiseParams, EngineCommand, Target};
    clear_config();
    let mut rig = Rig::new();
    rig.source("external.mic", 1000.0, 0.1);
    rig.settle(250);
    let mut mic = strip(1);
    mic.kind = StripKind::Hardware;
    mic.hw_key = Some("external.mic".into());
    mic.mute = true;
    mic.routes.insert(lm_protocol::BusId::A1, true);
    let other = strip(2);
    let profile = lm_engine::persist::Profile {
        studio: Default::default(),
        apps: Default::default(),
        volume_device: None,
        take_default_output: false,
        strips: vec![mic.clone(), other.clone()],
        buses: vec![bus_a1()],
    };
    lm_engine::persist::save_profile("Default", &profile).unwrap();
    let mut e = RunningEngine::start();
    e.wait("mic online", |s| s.strips[0].online && s.strips[1].online);
    rig.settle(400);
    let serial = |name: &str| rig.state.borrow().model.node_by_name(name).map(|n| n.serial);
    let other_before = serial(&other.node_base()).unwrap();
    let old = serial(&mic.control_node()).unwrap();
    assert_eq!(rig.link_count("external.mic", &mic.control_node()), 2);

    let voice = DenoiseParams { enabled: true, hold_ms: 842, threshold_pct: 60, ..Default::default() };
    e.send(EngineCommand::SetDenoiseParams { strip: 1, params: voice });
    e.wait("voice preference", |s| s.strips[0].denoise == voice);
    rig.settle(600);
    if let Some(expected) = expected_provider_error() {
        assert_eq!(e.state.blocked_mics[&1], expected);
    }
    if e.state.blocked_mics.contains_key(&1) {
        assert!(std::env::var_os("LM_TEST_RNNOISE").is_none(), "expected the test provider");
        assert!(!e.state.strips[0].online);
        assert_eq!(serial(&mic.control_node()), None);
        assert_eq!(rig.link_count("external.mic", &mic.control_node()), 0);
        assert_eq!(rig.link_count(&mic.out_node(), &bus_a1().in_node()), 0);
        e.send(EngineCommand::RetryHardware { target: Target::Strip { strip: 1 } });
    } else {
        e.wait("processed mic", |s| s.strips[0].online);
        let new = serial(&mic.control_node()).unwrap();
        assert_ne!(old, new);
        assert_eq!(rig.link_count("external.mic", &mic.control_node()), 2);
        assert_eq!(rig.link_count(&mic.out_node(), &bus_a1().in_node()), 2);
        e.send(EngineCommand::SetDenoiseParams { strip: 1, params: DenoiseParams { hold_ms: 223, ..voice } });
        e.wait("live hold", |s| s.strips[0].denoise.hold_ms == 223);
        let mut eq = EqParams { enabled: true, ..Default::default() };
        eq.bands[0].gain_db = 2.5;
        e.send(EngineCommand::SetEqParams { strip: 1, params: eq.clone() });
        let (reply, rx) = std::sync::mpsc::channel();
        e.send(EngineCommand::Snapshot { reply });
        let snapshot = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(snapshot.strips[0].eq, eq);
        assert_eq!(snapshot.strips[0].denoise.hold_ms, 223);
        rig.settle(300);
        assert_eq!(serial(&mic.control_node()), Some(new));
    }
    assert!(e.state.strips[0].mute);
    e.send(EngineCommand::SetDenoiseParams { strip: 1, params: DenoiseParams::default() });
    e.wait("manual bypass", |s| !s.strips[0].denoise.enabled && s.strips[0].online);
    rig.settle(400);
    assert_eq!(rig.link_count("external.mic", &mic.control_node()), 2);
    assert_eq!(serial(&other.node_base()), Some(other_before));
    e.stop();
    clear_config();
}

#[test]
#[ignore = "requires the private daemon"]
fn recording_uses_only_the_selected_bus_and_finishes_on_profile_switch() {
    use lm_protocol::{BusId, EngineCommand};
    let dir = clear_config();
    let mut input = strip(1);
    input.routes.insert(BusId::A1, true);
    let profile = lm_engine::persist::Profile {
        studio: Default::default(),
        apps: Default::default(), volume_device: None, take_default_output: false,
        strips: vec![input.clone()], buses: vec![bus_a1()],
    };
    lm_engine::persist::save_profile("Default", &profile).unwrap();
    let mut e = RunningEngine::start();
    e.wait("bus", |s| s.buses[0].online);
    let mut rig = Rig::new();
    rig.tone("lm.test.record", 1000., 0.1);
    rig.settle(400);
    rig.route("lm.test.record", &input.node_base(), true);
    rig.settle(300);
    let path = dir.join("bus.wav");
    let start = |engine: &RunningEngine, profile: &str, path| {
        let (reply, result) = std::sync::mpsc::channel();
        engine.send(EngineCommand::StartRecording {
            buses: vec![BusId::A1],
            generation: engine.state.studio.generation,
            gain: 0,
            path,
            profile: profile.into(),
            reply,
        });
        result.recv_timeout(Duration::from_secs(2)).unwrap()
    };
    assert!(start(&e, "Stale profile", path.clone()).is_err());
    assert!(!path.exists());
    start(&e, "Default", path.clone()).unwrap();
    assert!(start(&e, "Default", dir.join("duplicate.wav")).is_err());
    e.wait("recording", |s| s.recording == Some(BusId::A1));
    rig.settle(1300);
    assert_eq!(rig.link_count(&bus_a1().tap_node(), "lm.meter.record"), 2);
    assert_eq!(rig.link_count(&input.out_node(), "lm.meter.record"), 0);
    e.send(EngineCommand::LoadProfile { name: "Other".into() });
    e.wait("WAV closed", |s| {
        s.recording.is_none() && s.recording_message.as_deref() != Some("Finishing WAV…")
    });
    assert_eq!(e.state.recording_message.as_deref(), Some("WAV saved"));
    rig.settle(300);
    assert_eq!(rig.link_count(&bus_a1().tap_node(), "lm.meter.record"), 0);
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize, bytes.len() - 44);
    assert!(bytes.len() > 48000 && bytes[44..].iter().any(|&v| v != 0));

    start(&e, "Other", dir.join("hide.wav")).unwrap();
    e.wait("recording again", |s| s.recording.is_some());
    rig.settle(500);
    e.send(EngineCommand::StopRecording { hidden: true });
    e.wait("hidden stop", |s| s.recording_message.as_deref().is_some_and(|m| m.contains("visible")));
    assert!(e.state.recording.is_none());

    let path = dir.join("shutdown.wav");
    start(&e, "Other", path.clone()).unwrap();
    rig.settle(500);
    e.send(EngineCommand::Shutdown);
    e.handle.finished.recv_timeout(Duration::from_secs(10)).unwrap();
    let bytes = std::fs::read(path).unwrap();
    assert!(bytes.len() > 44);
    assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize, bytes.len() - 44);
    clear_config();
}

#[test]
#[ignore = "private test server only"]
fn voice_switch_never_connects_either_old_dry_output_to_the_new_bus() {
    use lm_protocol::{BusId, EngineCommand};
    clear_config();
    let mut rig = Rig::new();
    let mut bus = bus_a1();
    bus.id = BusId::B1;
    bus.target_hw_key = None;
    let mut mics = vec![strip(1), strip(2)];
    for mic in &mut mics {
        let name = format!("external.mic{}", mic.id);
        rig.source(&name, 550., 0.1);
        mic.kind = StripKind::Hardware;
        mic.hw_key = Some(name);
    }
    rig.settle(300);
    let mut p = lm_engine::persist::Profile {
        studio: Default::default(),
        apps: Default::default(),
        volume_device: None,
        take_default_output: false,
        strips: mics,
        buses: vec![bus.clone()],
    };
    lm_engine::persist::save_profile("Default", &p).unwrap();
    for s in &mut p.strips {
        s.denoise.enabled = true;
        s.routes.insert(bus.id, true);
    }
    lm_engine::persist::save_profile("Voice", &p).unwrap();
    lm_engine::persist::save_profile("Also voice", &p).unwrap();
    let mut e = RunningEngine::start();
    e.wait("both mics live", |s| {
        s.strips.iter().all(|m| m.online) && s.buses[0].online
    });
    rig.settle(400);
    let serial = |name: &str| rig.state.borrow().model.node_by_name(name).unwrap().serial;
    let old: Vec<_> = p.strips.iter().map(|s| serial(&s.out_node())).collect();
    let target = serial(&bus.in_node());
    for mic in &p.strips {
        assert_eq!(
            rig.link_count(mic.hw_key.as_ref().unwrap(), &mic.control_node()),
            2
        );
        assert_eq!(rig.link_count(&mic.out_node(), &bus.in_node()), 0);
    }
    e.send(EngineCommand::LoadProfile {
        name: "Voice".into(),
    });
    e.wait("switch", |s| s.profile_name == "Voice");
    rig.settle(500);
    for id in old {
        assert!(
            !rig.state.borrow().seen_links.contains(&(id, target)),
            "transient dry link from {id} to {target}"
        );
    }
    if std::env::var_os("LM_TEST_RNNOISE").is_some() {
        e.wait("both replacement filters", |s| {
            s.strips.iter().all(|m| m.online)
        });
        for mic in &p.strips {
            assert_eq!(rig.link_count(&mic.out_node(), &bus.in_node()), 2);
        }
    } else if let Some(expected) = expected_provider_error() {
        assert_eq!(e.state.blocked_mics.len(), 2);
        assert!(e.state.blocked_mics.values().all(|m| m == expected));
        e.send(EngineCommand::LoadProfile {
            name: "Also voice".into(),
        });
        e.wait("another blocked profile", |s| {
            s.profile_name == "Also voice"
        });
        assert_eq!(e.state.blocked_mics.len(), 2);
        assert!(e.state.blocked_mics.values().all(|m| m == expected));
        assert!(e.state.strips.iter().all(|s| !s.online));
    }
    e.stop();
    clear_config();
}

fn expected_provider_error() -> Option<&'static str> {
    if std::env::var_os("LM_TEST_BROKEN_RNNOISE").is_some() {
        assert!(std::env::var_os("LM_TEST_RNNOISE").is_none());
        return Some("Voice filter failed to load");
    }
    let dir = std::env::var_os("LINUXMEETER_RNNOISE_DIR")?;
    (!std::path::Path::new(&dir)
        .join("librnnoise_ladspa.so")
        .is_file())
    .then_some("RNNoise LADSPA plug-in missing")
}

#[test]
#[ignore = "private test server only"]
fn voice_switch_malformed_settings_block_only_the_affected_mic_at_startup() {
    use lm_protocol::{DenoiseParams, EngineCommand};
    let dir = clear_config();
    let mut rig = Rig::new();
    rig.source("external.mic", 550., 0.1);
    rig.settle(250);
    let mut mic = strip(1);
    mic.kind = StripKind::Hardware;
    mic.hw_key = Some("external.mic".into());
    mic.denoise.enabled = true;
    mic.routes.insert(bus_a1().id, true);
    let p = lm_engine::persist::Profile {
        studio: Default::default(),
        apps: Default::default(),
        volume_device: None,
        take_default_output: false,
        strips: vec![mic.clone(), strip(2)],
        buses: vec![bus_a1()],
    };
    lm_engine::persist::save_profile("Default", &p).unwrap();
    let path = dir.join("profiles/Default.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        path,
        text.replace("thresholdPct = 60", "thresholdPct = 300"),
    )
    .unwrap();
    let mut e = RunningEngine::start();
    e.wait("unaffected strip", |s| s.strips[1].online);
    assert!(e.state.blocked_mics[&1].contains("Invalid"));
    assert!(e.state.strips[0].denoise.enabled);
    assert!(!e.state.strips[0].online);
    rig.settle(400);
    assert!(!rig.node_exists(&mic.control_node()));
    e.send(EngineCommand::SetDenoiseParams {
        strip: 1,
        params: DenoiseParams {
            enabled: true,
            hold_ms: 310,
            ..Default::default()
        },
    });
    e.wait("explicit repair", |s| !s.strips[0].denoise.invalid);
    assert!(e.state.strips[0].denoise.enabled);
    if let Some(expected) = expected_provider_error() {
        assert_eq!(e.state.blocked_mics[&1], expected);
    } else if std::env::var_os("LM_TEST_RNNOISE").is_some() {
        e.wait("repaired filter", |s| s.strips[0].online);
    }
    e.stop();
    clear_config();
}

#[test]
#[ignore = "private test server only"]
fn separate_voice_chat_and_clips() {
    use lm_protocol::{BusId, EngineCommand, Target};
    clear_config();
    let mut rig = Rig::new();
    let mut inputs = [strip(1), strip(2), strip(3), strip(4)];
    let sources = [
        "test.firstmic",
        "test.secondmic",
        "lm.test.chat",
        "lm.test.clips",
    ];
    let expected = [
        [false, true, true],
        [false, true, true],
        [true, false, false],
        [false, false, true],
    ];
    let mut buses = [bus_a1(), bus_a1(), bus_a1()];
    buses[1].id = BusId::B1;
    buses[2].id = BusId::B2;
    for b in &mut buses[1..] {
        b.target_hw_key = None;
        b.label = format!("{:?}", b.id);
    }
    for (i, s) in inputs.iter_mut().enumerate() {
        if i < 2 {
            rig.source(sources[i], [330., 550.][i], 0.1);
        } else {
            rig.tone(sources[i], [770., 990.][i - 2], 0.1);
        }
        s.label = sources[i].to_string();
        s.mute = true;
        if i < 2 {
            s.kind = StripKind::Hardware;
            s.hw_key = Some(sources[i].into());
        }
        for (j, b) in buses.iter().enumerate() {
            s.routes.insert(b.id, expected[i][j]);
        }
    }
    rig.settle(400);
    let profile = lm_engine::persist::Profile {
        studio: Default::default(),
        apps: Default::default(),
        volume_device: None,
        take_default_output: false,
        strips: inputs.to_vec(),
        buses: buses.to_vec(),
    };
    lm_engine::persist::save_profile("Default", &profile).unwrap();
    let mut e = RunningEngine::start();
    e.wait("all strips and buses", |state| {
        state.strips.iter().all(|s| s.online) && state.buses.iter().all(|b| b.online)
    });
    rig.settle(500);
    for i in 2..4 {
        rig.route(sources[i], &inputs[i].node_base(), true);
    }
    let meters = buses
        .each_ref()
        .map(|b| rig.tap(&format!("test{:?}", b.id), &b.tap_node()));
    rig.settle(500);
    for (i, s) in inputs.iter().enumerate() {
        for (j, b) in buses.iter().enumerate() {
            assert_eq!(
                rig.link_count(&s.out_node(), &b.in_node()),
                if expected[i][j] { 2 } else { 0 }
            );
        }
        let target = Target::Strip { strip: s.id };
        e.send(EngineCommand::SetMute {
            target,
            mute: false,
        });
        e.wait("live input", |state| !state.strips[i].mute);
        rig.settle(400);
        for tap in &meters {
            tap.drain();
        }
        rig.settle(500);
        let peaks = meters.each_ref().map(|tap| tap.drain()[0]);
        println!("{} -> A1/B1/B2 peaks in dBFS {:?}", sources[i], peaks);
        for (j, v) in peaks.into_iter().enumerate() {
            if expected[i][j] {
                assert!((v + 20.).abs() < 2., "wanted source {i} bus {j}, {v}");
            } else {
                assert!(v < -75., "leak source {i} bus {j}, {v}");
            }
        }
        e.send(EngineCommand::SetMute { target, mute: true });
        e.wait("input muted", |state| state.strips[i].mute);
    }
    e.stop();
    clear_config();
}

#[test]
#[ignore = "private test server only"]
fn virtual_mic_cut_slope_and_hardware_reconnect_are_independent() {
    use lm_protocol::{BusId, EngineCommand, EqBand, EqBandKind, Target};
    clear_config();
    let mut rig = Rig::new();
    let mut input = strip(1);
    input.routes.insert(BusId::A1, true);
    input.routes.insert(BusId::B1, true);
    let a = bus_a1();
    let mut b = a.clone();
    b.id = BusId::B1;
    b.label = "Test B1".into();
    b.target_hw_key = None;
    let profile = lm_engine::persist::Profile {
        studio: Default::default(),
        apps: Default::default(),
        volume_device: None,
        take_default_output: false,
        strips: vec![input.clone()],
        buses: vec![a.clone(), b.clone()],
    };
    lm_engine::persist::save_profile("Default", &profile).unwrap();
    let mut e = RunningEngine::start();
    e.wait("input and both buses", |s| {
        s.strips[0].online && s.buses.iter().all(|b| b.online)
    });
    rig.tone("lm.test.cuts", 1000., 0.1);
    rig.settle(300);
    rig.route("lm.test.cuts", &input.node_base(), true);
    let speakers = rig.tap("check_a", &a.tap_node());
    let mic = rig.tap("check_b", &b.tap_node());
    rig.settle(500);
    let flat = rig.measure(&mic, 400)[0];
    assert!((flat + 20.).abs() < 2.);
    let cut = |slope| {
        let eq = EqParams {
            enabled: true,
            bands: vec![EqBand {
                kind: EqBandKind::LowCut,
                slope,
                freq_hz: 2000.,
                q: 0.7,
                gain_db: 0.,
            }],
            color: EqParams::color_defaults().to_vec(),
        };
        e.send(EngineCommand::SetBusEqParams {
            bus: BusId::B1,
            params: eq,
        });
        rig.settle(400);
        rig.measure(&mic, 400)[0]
    };
    let gentle = cut(0);
    let steep = cut(3);
    assert!(
        flat - gentle > 5. && gentle - steep > 12.,
        "B1 flat {flat}, x1 {gentle}, x4 {steep}"
    );
    assert!((rig.measure(&speakers, 400)[0] - flat).abs() < 1.);
    let serial = |name: &str| rig.state.borrow().model.node_by_name(name).unwrap().serial;
    let a_before = serial(&a.tap_node());
    let b_before = serial(&b.tap_node());
    let input_before = serial(&input.node_base());
    e.send(EngineCommand::RetryHardware {
        target: Target::Bus { bus: BusId::A1 },
    });
    rig.settle(700);
    assert_ne!(a_before, serial(&a.tap_node()));
    assert_eq!(b_before, serial(&b.tap_node()));
    assert_eq!(input_before, serial(&input.node_base()));
    assert_eq!(rig.link_count(&a.tap_node(), SINK), 2);
    assert!((rig.measure(&mic, 400)[0] - steep).abs() < 1.);
    e.stop();
    clear_config();
}

#[test]
#[ignore = "private test server only"]
fn unassigned_outputs_stay_outputs_through_a5_and_reattach() {
    use lm_protocol::{BusId, EngineCommand};
    clear_config();
    let rig = Rig::new();
    let mut e = RunningEngine::start();
    for id in [BusId::A3, BusId::A4, BusId::A5] {
        e.send(EngineCommand::AddBus { hardware: true });
        e.wait("new hardware bus", |s| {
            s.buses
                .iter()
                .any(|b| b.id == id && b.online && b.target_hw_key.is_none())
        });
    }
    rig.settle(450);
    assert!(!rig.node_exists("lm.bus.a5"));
    assert!(rig.node_exists("lm.bus.a5.out"));
    assert_eq!(rig.link_count("lm.bus.a5.out", SINK), 0);
    for name in [SINK, ""] {
        e.send(EngineCommand::SetBusTarget {
            bus: BusId::A5,
            hw_key: name.into(),
            channels: None,
        });
        rig.settle(600);
        assert_eq!(
            rig.link_count("lm.bus.a5.out", SINK),
            if name.is_empty() { 0 } else { 2 }
        );
    }
    e.stop();
    let mut e = RunningEngine::start();
    e.wait("restored", |s| {
        s.buses
            .iter()
            .any(|b| b.id == BusId::A5 && b.online && b.target_hw_key.is_none())
    });
    rig.settle(400);
    assert_eq!(rig.link_count("lm.bus.a5.out", SINK), 0);
    e.stop();
    clear_config();
}

use lm_protocol::studio::{Action as Studio, Request as Local};

impl RunningEngine {
    fn local(&mut self, request: Local) -> Result<(), String> {
        let (reply, rx) = std::sync::mpsc::channel();
        self.send(lm_protocol::EngineCommand::Studio {
            generation: self.state.studio.generation,
            request,
            reply,
        });
        let result = rx.recv_timeout(Duration::from_secs(4)).unwrap();
        self.snapshot();
        result
    }
    fn snapshot(&mut self) {
        let (reply, rx) = std::sync::mpsc::channel();
        self.send(lm_protocol::EngineCommand::Snapshot { reply });
        self.state = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        while self.handle.evt_rx.try_recv().is_ok() {}
    }
    fn studio(&mut self, action: Studio) -> Result<(), String> {
        self.local(Local::Action(action))
    }
}

fn studio_rig() -> (Rig, RunningEngine, BusState, BusState) {
    use lm_protocol::BusId;
    clear_config();
    let mut rig = Rig::new();
    let a = bus_a1();
    let mut b = a.clone();
    b.id = BusId::B1;
    b.target_hw_key = None;
    b.label = "Voice".into();
    rig.source("test.studio", 1000., 0.1);
    rig.settle(250);
    let mut input = strip(1);
    input.kind = StripKind::Hardware;
    input.hw_key = Some("test.studio".into());
    input.routes.insert(b.id, true);
    let p = lm_engine::persist::Profile {
        studio: Default::default(),
        apps: Default::default(),
        volume_device: None,
        take_default_output: false,
        strips: vec![input],
        buses: vec![a.clone(), b.clone()],
    };
    lm_engine::persist::save_profile("Default", &p).unwrap();
    let mut e = RunningEngine::start();
    e.wait("mixer", |s| {
        s.strips[0].online && s.buses.iter().all(|x| x.online)
    });
    rig.settle(500);
    e.snapshot();
    (rig, e, a, b)
}

#[test]
#[ignore = "private test server only"]
fn studio_monitor_effects_playback_and_stop() {
    use lm_protocol::studio::Effect;
    let (mut rig, mut e, a, b) = studio_rig();
    let headset = rig.tap("headset", &a.tap_node());
    let mic = rig.tap("mic", &b.tap_node());
    rig.settle(400);
    let level = |tap: &MeterAccum| rig.measure(tap, 350)[0];
    assert!(level(&headset) < -70.);
    e.studio(Studio::Listen {
        source: b.id,
        output: a.id,
    })
    .unwrap();
    rig.settle(500);
    assert!((level(&mic) + 20.).abs() < 1.);
    let heard = level(&headset);
    assert!((heard + 32.).abs() < 1.5, "audition {heard}");
    e.studio(Studio::Stop {
        session: "listen".into(),
    })
    .unwrap();
    rig.settle(300);
    assert!(level(&headset) < -70.);
    assert!(e
        .studio(Studio::Return {
            effect: Effect::Echo,
            inputs: vec![1],
            outputs: vec![a.id],
            level: -6
        })
        .is_err());
    for (effect, key) in [(Effect::Echo, "echo"), (Effect::Room, "room")] {
        let action = Studio::Return {
            effect,
            inputs: vec![1],
            outputs: vec![b.id],
            level: -6,
        };
        if effect == Effect::Room {
            e.local(Local::Room {
                action,
                file: lm_engine::studio_audio::room().unwrap(),
            })
            .unwrap()
        } else {
            e.studio(action).unwrap()
        }
        rig.settle(1100);
        e.snapshot();
        assert!(
            e.state.studio.sessions.contains_key(key),
            "{:?}",
            e.state.studio.notice
        );
        let wet = level(&mic);
        assert!((wet + 20.).abs() > 0.2, "{key} missing {wet}");
        assert!(level(&headset) < -70.);
        e.studio(Studio::Stop {
            session: key.into(),
        })
        .unwrap();
        rig.settle(350);
        assert!((level(&mic) + 20.).abs() < 1.);
    }
    let pcm: Vec<_> = (0..48000)
        .flat_map(|i| {
            let x = ((i as f32 * 0.17).sin() * 8192.) as i16;
            [x.to_le_bytes(), x.to_le_bytes()].concat()
        })
        .collect();
    e.local(Local::Play {
        outputs: vec![a.id],
        gain: -6,
        pcm: pcm.into(),
    })
    .unwrap();
    rig.settle(200);
    let played = level(&headset);
    assert!((played + 18.).abs() < 1.5, "playback {played}");
    assert!((level(&mic) + 20.).abs() < 1.);
    rig.settle(900);
    e.snapshot();
    assert!(!e.state.studio.sessions.contains_key("play"));
    assert!(level(&headset) < -70.);
    e.stop();
    clear_config();
}

#[test]
#[ignore = "private test server only"]
fn studio_vban_loopback_is_explicit_filtered_and_unrouted() {
    if std::env::var_os("LM_TEST_VBAN").is_none() {
        eprintln!("Set LM_TEST_VBAN=1 with libpipewire-module-vban-send for loopback checks.");
        return;
    }
    use std::net::UdpSocket;
    let (mut rig, mut e, a, b) = studio_rig();
    let meter = rig.tap("receive", &a.tap_node());
    let listener = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let mut buf = [0; 2048];
    assert!(listener.recv(&mut buf).is_err());
    e.studio(Studio::Send {
        bus: b.id,
        address: "127.0.0.1".into(),
        name: "Test".into(),
        port,
    })
    .unwrap();
    rig.settle(500);
    let n = listener.recv(&mut buf).unwrap();
    assert_eq!(&buf[..4], b"VBAN");
    assert_eq!(&buf[8..12], b"Test");
    assert!(buf[28..n].iter().any(|x| *x != 0));
    e.studio(Studio::Stop {
        session: "send".into(),
    })
    .unwrap();
    rig.settle(150);
    listener.set_nonblocking(true).unwrap();
    let mut drain = [0; 2048];
    for _ in 0..1024 {
        if listener.recv(&mut drain).is_err() {
            break;
        }
    }
    rig.settle(250);
    assert!(listener.recv(&mut drain).is_err());
    drop(listener);
    e.studio(Studio::Receive {
        listen: "127.0.0.1".into(),
        sender: "127.0.0.1".into(),
        port,
        name: "Test".into(),
    })
    .unwrap();
    let send = |ip: &str, packet: &[u8]| {
        let sock = UdpSocket::bind((ip, 0)).unwrap();
        for i in 0u32..16 {
            let mut p = packet.to_vec();
            p[24..28].copy_from_slice(&i.to_le_bytes());
            sock.send_to(&p, ("127.0.0.1", port)).unwrap();
            rig.settle(5);
        }
        rig.settle(200);
    };
    rig.settle(300);
    let nodes = rig.node_names_starting_with("lm.session.");
    assert_eq!(nodes.len(), 1);
    assert_eq!(rig.link_count(&nodes[0], &b.in_node()), 0);
    assert_eq!(rig.link_count(&nodes[0], &a.in_node()), 0);
    e.studio(Studio::RouteReceiver { output: Some(a.id) })
        .unwrap();
    rig.settle(350);
    assert_eq!(rig.link_count(&nodes[0], &a.in_node()), 2);
    meter.drain();
    send("127.0.0.2", &buf[..n]);
    assert!(meter.drain()[0] < -75., "wrong sender reached bus");
    buf[8] = b'X';
    send("127.0.0.1", &buf[..n]);
    assert!(meter.drain()[0] < -75., "wrong stream reached bus");
    buf[8] = b'T';
    send("127.0.0.1", &buf[..n]);
    let peak = meter.drain()[0];
    assert!(
        peak > -30.,
        "no accepted audio {peak}, header {:?}",
        &buf[..28]
    );
    assert!(rig.measure(&meter, 250)[0] < -75., "stale audio");
    e.studio(Studio::Stop {
        session: "receive".into(),
    })
    .unwrap();
    rig.settle(250);
    assert!(rig.node_names_starting_with("lm.session.").is_empty());
    e.stop();
    clear_config();
}

#[test]
#[ignore = "private test server only"]
fn studio_talk_pads_and_exact_profiles() {
    use lm_engine::persist;
    use lm_protocol::{EngineCommand, Target};
    let (rig, mut e, a, b) = studio_rig();
    let mic = e.state.strips[0].clone();
    let source = mic.hw_key.as_deref().unwrap();
    let count = || rig.link_count(source, &mic.control_node());
    let serial = || {
        rig.state
            .borrow()
            .model
            .node_by_name(&mic.control_node())
            .unwrap()
            .serial
    };
    let initial = serial();
    e.studio(Studio::SavePad {
        name: "Call".into(),
    })
    .unwrap();
    e.send(EngineCommand::SetRoute {
        strip: 1,
        bus: a.id,
        on: true,
    });
    e.send(EngineCommand::SetRoute {
        strip: 1,
        bus: b.id,
        on: false,
    });
    e.send(EngineCommand::SetMute {
        target: Target::Strip { strip: 1 },
        mute: true,
    });
    for _ in 0..2 {
        e.studio(Studio::RunPad {
            name: "Call".into(),
        })
        .unwrap();
    }
    rig.settle(300);
    assert!(e.state.strips[0].mute);
    assert_eq!(rig.link_count(&mic.out_node(), &a.in_node()), 0);
    assert_eq!(rig.link_count(&mic.out_node(), &b.in_node()), 2);
    e.studio(Studio::Arm { strip: 1, on: true }).unwrap();
    e.send(EngineCommand::SetMute {
        target: Target::Strip { strip: 1 },
        mute: false,
    });
    rig.settle(250);
    assert_eq!(count(), 0);
    e.studio(Studio::Press { token: 1 }).unwrap();
    rig.settle(150);
    assert_eq!(count(), 2);
    e.studio(Studio::Renew { token: 1 }).unwrap();
    rig.settle(650);
    assert_eq!(count(), 0);
    assert!(e.studio(Studio::Renew { token: 1 }).is_err());
    e.studio(Studio::Press { token: 2 }).unwrap();
    e.send(EngineCommand::ReleaseTalk);
    rig.settle(200);
    assert_eq!(count(), 0);
    assert!(e
        .studio(Studio::Rename {
            from: "Default".into(),
            to: "../unsafe".into()
        })
        .is_err());
    e.studio(Studio::Rename {
        from: "Default".into(),
        to: "Desk".into(),
    })
    .unwrap();
    assert_eq!(initial, serial());
    assert_eq!(persist::load_config().last_profile, "Desk");
    let mut p = persist::load_profile("Desk").unwrap();
    assert_eq!(p.studio.talk, vec![1]);
    assert_eq!(p.studio.pads.len(), 1);
    p.buses[0].target_hw_key = Some("alsa_output.unplugged".into());
    p.strips[0].gain_db = -24.;
    persist::save_profile("Saved", &p).unwrap();
    assert!(e
        .studio(Studio::Rename {
            from: "Desk".into(),
            to: "Saved".into()
        })
        .is_err());
    let original = persist::read_profile_text("Saved").unwrap();
    e.studio(Studio::Exact {
        name: "Saved".into(),
    })
    .unwrap();
    assert!(e.state.studio.exact);
    assert_eq!(e.state.buses[0].target_hw_key, p.buses[0].target_hw_key);
    e.send(EngineCommand::SetGain {
        target: Target::Strip { strip: 1 },
        db: -12.,
    });
    // Leaving a preview must not carry its missing device to a normal profile.
    e.send(EngineCommand::LoadProfile {
        name: "Desk".into(),
    });
    rig.settle(750);
    e.snapshot();
    assert!(!e.state.studio.exact);
    assert_eq!(e.state.buses[0].target_hw_key, a.target_hw_key);
    assert_eq!(persist::read_profile_text("Saved").unwrap(), original);
    e.studio(Studio::Exact {
        name: "Saved".into(),
    })
    .unwrap();
    e.send(EngineCommand::SetGain {
        target: Target::Strip { strip: 1 },
        db: -12.,
    });
    e.send(EngineCommand::SaveProfileAs {
        name: "Editable".into(),
    });
    rig.settle(600);
    e.snapshot();
    assert!(!e.state.studio.exact);
    assert_eq!(persist::read_profile_text("Saved").unwrap(), original);
    assert_eq!(
        persist::load_profile("Editable").unwrap().strips[0].gain_db,
        -12.
    );
    assert_eq!(rig.link_count(&a.tap_node(), SINK), 0);
    assert_eq!(count(), 0);
    e.stop();
    clear_config();
}

#[test]
#[ignore = "private test server only"]
fn studio_delay_deesser_and_summed_recording() {
    use lm_protocol::{EngineCommand, Target};
    let (mut rig, mut e, a, b) = studio_rig();
    let tap = rig.tap("speech", &b.tap_node());
    rig.settle(350);
    e.studio(Studio::Deess { strip: 1, on: true }).unwrap();
    rig.settle(750);
    e.snapshot();
    assert!(e.state.strips[0].online);
    let low = rig.measure(&tap, 400)[0];
    assert!((low + 20.).abs() < 2., "low tone {low}");
    rig.source("test.hiss", 8400., 0.1);
    rig.settle(300);
    e.send(EngineCommand::SetStripDevice {
        strip: 1,
        hw_key: "test.hiss".into(),
        channels: None,
    });
    rig.settle(750);
    e.snapshot();
    let high = rig.measure(&tap, 400)[0];
    assert!(high < low - 3. && high > -55., "de-esser {low} to {high}");
    e.studio(Studio::Deess {
        strip: 1,
        on: false,
    })
    .unwrap();
    rig.settle(750);
    e.snapshot();
    assert!((rig.measure(&tap, 300)[0] + 20.).abs() < 2.);
    assert!(e.studio(Studio::Delay { bus: b.id, ms: 501 }).is_err());
    // Delay must affect the signal, not just survive serialization.
    e.send(EngineCommand::SetMute {
        target: Target::Strip { strip: 1 },
        mute: true,
    });
    rig.settle(250);
    e.studio(Studio::Delay { bus: b.id, ms: 500 }).unwrap();
    rig.settle(1000);
    e.snapshot();
    e.send(EngineCommand::SetMute {
        target: Target::Strip { strip: 1 },
        mute: false,
    });
    assert!(
        rig.measure(&tap, 320)[0] < -70.,
        "500 ms bus leaked the attack"
    );
    rig.settle(280);
    let delayed = rig.measure(&tap, 300)[0];
    assert!(
        (delayed + 20.).abs() < 2.,
        "missing delayed signal {delayed}"
    );
    e.send(EngineCommand::SetMute {
        target: Target::Bus { bus: b.id },
        mute: true,
    });
    rig.settle(180);
    assert!(rig.measure(&tap, 200)[0] < -70.);
    rig.settle(500);
    e.snapshot();
    e.studio(Studio::Delay { bus: b.id, ms: 0 }).unwrap();
    e.send(EngineCommand::SetMute {
        target: Target::Bus { bus: b.id },
        mute: false,
    });
    e.send(EngineCommand::SetRoute {
        strip: 1,
        bus: a.id,
        on: true,
    });
    rig.settle(750);
    e.snapshot();
    let path = lm_engine::persist::config_dir().join("sum.wav");
    let (reply, rx) = std::sync::mpsc::channel();
    e.send(EngineCommand::StartRecording {
        profile: "Default".into(),
        generation: e.state.studio.generation,
        buses: vec![a.id, b.id],
        gain: 0,
        path: path.clone(),
        reply,
    });
    rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
    rig.settle(1200);
    e.send(EngineCommand::RemoveBus { bus: b.id });
    rig.settle(600);
    e.snapshot();
    assert_eq!(e.state.recording_message.as_deref(), Some("WAV saved"));
    assert!(e.state.recording.is_none());
    let bytes = std::fs::read(path).unwrap();
    let peak = bytes[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|v| i16::from_le_bytes(*v).unsigned_abs())
        .max()
        .unwrap();
    assert!(
        (2850..3600).contains(&peak),
        "expected normalized coherent sum, peak {peak}"
    );
    e.stop();
    clear_config();
}

#[test]
#[ignore = "private test server only"]
fn duplicate_mic_ids_never_link_or_override_mute() {
    use lm_engine::persist;
    use lm_protocol::{BusId, EngineCommand};

    let dir = clear_config();
    let mut rig = Rig::new();
    rig.source("test.first", 330., 0.1);
    rig.source("test.second", 550., 0.1);
    rig.settle(300);
    let mut b = bus_a1();
    b.id = BusId::B2;
    b.target_hw_key = None;
    let mut first = strip(8);
    first.kind = StripKind::Hardware;
    first.hw_key = Some("test.first".into());
    first.mute = true;
    let mut second = first.clone();
    second.hw_key = Some("test.second".into());
    second.mute = false;
    second.denoise.enabled = true;
    second.routes.insert(b.id, true);
    let mut p = persist::Profile {
        studio: Default::default(),
        apps: Default::default(),
        volume_device: None,
        take_default_output: false,
        strips: vec![first.clone(), second],
        buses: vec![b.clone()],
    };
    let text = persist::profile_toml(&p).unwrap();
    assert!(persist::save_profile_text("Bad", &text).is_err());
    let file = dir.join("profiles/Bad.toml");
    std::fs::write(&file, &text).unwrap();
    persist::save_config(&persist::Config {
        last_profile: "Bad".into(),
    })
    .unwrap();
    // Keep one legitimate mic in the fallback. Recovery must mute it.
    p.strips = vec![strip(1)];
    p.strips[0].kind = StripKind::Hardware;
    p.strips[0].hw_key = Some("test.first".into());
    p.strips[0].routes.insert(b.id, true);
    persist::save_profile("Default", &p).unwrap();

    let mut e = RunningEngine::start();
    let mic = rig.tap("protected", &b.tap_node());
    rig.settle(900);
    e.snapshot();
    assert_eq!(e.state.profile_name, "Default");
    assert!(e.state.strips[0].mute && e.state.strips[0].online);
    assert_eq!(
        std::fs::read_to_string(file.with_extension("toml.damaged")).unwrap(),
        text
    );
    std::fs::write(&file, &text).unwrap();
    assert!(e.studio(Studio::Exact { name: "Bad".into() }).is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    e.send(EngineCommand::LoadProfile { name: "Bad".into() });
    e.snapshot();
    assert_eq!(e.state.profile_name, "Default");
    assert!(!file.exists());
    e.studio(Studio::Arm { strip: 1, on: true }).unwrap();
    e.studio(Studio::SavePad {
        name: "Quiet".into(),
    })
    .unwrap();
    e.studio(Studio::Press { token: 1 }).unwrap();
    assert!(rig.measure(&mic, 280)[0] < -70.);
    e.studio(Studio::RunPad {
        name: "Quiet".into(),
    })
    .unwrap();
    assert!(e.state.strips[0].mute && !e.state.studio.transmitting);
    assert!(rig.measure(&mic, 300)[0] < -70.);
    assert!(!rig
        .state
        .borrow()
        .seen_routes
        .iter()
        .any(|(from, to)| from == "test.second"
            || to == &first.control_node()
            || from == &first.out_node()));
    e.stop();
    clear_config();
}

#[test]
#[ignore = "private test server only"]
fn capture_requires_a_live_source_even_after_name_reuse() {
    let (mut rig, mut e, _, b) = studio_rig();
    let key = "test.studio";
    let cap = e.state.strips[0].control_node();
    assert_eq!(rig.link_count(key, &cap), 2);
    rig.tones.clear();
    rig.settle(350);
    rig.state.borrow_mut().seen_routes.clear();
    let sink = sink_with_ports(&rig, key, "FL,FR", true);
    rig.settle(500);
    e.snapshot();
    assert!(!e.state.strips[0].online);
    {
        let state = rig.state.borrow();
        let node = state.model.node_by_name(key).unwrap();
        assert_eq!(node.media_class, "Audio/Sink");
        assert!(!state
            .model
            .node_ports(node.id, PortDirection::Out)
            .is_empty());
        assert!(!state.seen_routes.iter().any(|(from, _)| from == key));
    }
    let mic = rig.tap("invalid", &b.tap_node());
    assert!(rig.measure(&mic, 250)[0] < -70.);
    drop(sink);
    rig.settle(350);
    rig.source(key, 330., 0.1);
    rig.settle(750);
    e.snapshot();
    assert!(e.state.strips[0].online);
    assert_eq!(rig.link_count(key, &cap), 2);
    assert!((rig.measure(&mic, 300)[0] + 20.).abs() < 1.);
    e.stop();
    clear_config();
}

#[test]
#[ignore = "private test server only"]
fn listening_stops_before_output_fallback() {
    use lm_protocol::EngineCommand;
    let (mut rig, mut e, a, b) = studio_rig();
    let headset = "alsa_output.lm-switch.analog-stereo";
    let speaker = "alsa_output.lm-switch.analog-surround-40";
    let primary = test_sink(&rig, headset, "FL,FR");
    let _fallback = sink_with_ports(&rig, speaker, "FL,FR", true);
    let out = rig.tap("fallback", speaker);
    rig.settle(350);
    e.send(EngineCommand::SetBusTarget {
        bus: a.id,
        hw_key: headset.into(),
        channels: None,
    });
    rig.settle(900);
    e.snapshot();
    assert_eq!(rig.link_count(&a.tap_node(), headset), 2);
    e.studio(Studio::Listen {
        source: b.id,
        output: a.id,
    })
    .unwrap();
    let audition = rig.tap("audition", &a.tap_node());
    rig.settle(500);
    assert!((rig.measure(&audition, 300)[0] + 32.).abs() < 1.);
    out.drain();
    drop(primary);
    rig.settle(750);
    e.snapshot();
    assert!(!e.state.studio.sessions.contains_key("listen"));
    assert_eq!(rig.link_count(&a.tap_node(), speaker), 0);
    assert!(!rig
        .state
        .borrow()
        .seen_routes
        .contains(&(a.tap_node(), speaker.into())));
    assert!(
        out.drain()[0] < -70.,
        "audition reached the replacement output"
    );
    // Positive control for the monitor tap after an explicit device change.
    e.send(EngineCommand::SetBusTarget {
        bus: a.id,
        hw_key: speaker.into(),
        channels: None,
    });
    rig.settle(800);
    assert_eq!(rig.link_count(&a.tap_node(), speaker), 2);
    e.send(EngineCommand::SetRoute {
        strip: 1,
        bus: a.id,
        on: true,
    });
    rig.settle(500);
    assert!((rig.measure(&out, 300)[0] + 20.).abs() < 1.);
    e.stop();
    clear_config();
}

#[test]
#[ignore = "private test daemon only"]
fn shared_returns_are_withdrawn() {
    use lm_protocol::{studio::Effect, EngineCommand as Cmd, Target};
    let (mut rig, mut e, a, b) = studio_rig();
    let headset = rig.tap("headset", &a.tap_node());
    let mic = rig.tap("mic", &b.tap_node());
    rig.settle(400);
    for (effect, key) in [(Effect::Echo, "echo"), (Effect::Room, "room")] {
        let start = |e: &mut RunningEngine, outputs| {
            let action = Studio::Return {
                effect,
                inputs: vec![1],
                outputs,
                level: -6,
            };
            if effect == Effect::Room {
                e.local(Local::Room {
                    action,
                    file: lm_engine::studio_audio::room().unwrap(),
                })
            } else {
                e.studio(action)
            }
        };
        assert!(start(&mut e, vec![b.id, a.id]).is_err());
        assert!(!e.state.studio.sessions.contains_key(key));
        for case in ["route", "mute", "solo", "talk"] {
            start(&mut e, vec![b.id]).unwrap();
            rig.settle(850);
            let wet = rig.measure(&mic, 150)[0];
            assert!((wet + 20.).abs() > 0.2 && wet > -50.);
            assert!(rig.measure(&headset, 120)[0] < -70.);
            match case {
                "route" => e.send(Cmd::SetRoute {
                    strip: 1,
                    bus: b.id,
                    on: false,
                }),
                "mute" => e.send(Cmd::SetMute {
                    target: Target::Strip { strip: 1 },
                    mute: true,
                }),
                "solo" => e.send(Cmd::SetSolo {
                    strip: 1,
                    solo: true,
                }),
                _ => e.studio(Studio::Arm { strip: 1, on: true }).unwrap(),
            }
            rig.settle(150);
            e.snapshot();
            assert!(!e.state.studio.sessions.contains_key(key));
            let after = rig.measure(&mic, 350)[0];
            let excluded = rig.measure(&headset, 130)[0];
            assert!(excluded < -70.);
            if case == "solo" {
                assert!((after + 20.).abs() < 0.5);
            } else {
                assert!(after < -70.);
            }
            eprintln!(
                "{key} {case}: before {wet:.2}, after {after:.2}, excluded {excluded:.2} dBFS"
            );
            if case == "talk" {
                assert!(start(&mut e, vec![b.id]).is_err());
                e.studio(Studio::Arm {
                    strip: 1,
                    on: false,
                })
                .unwrap();
            }
            e.send(Cmd::SetRoute {
                strip: 1,
                bus: b.id,
                on: true,
            });
            e.send(Cmd::SetMute {
                target: Target::Strip { strip: 1 },
                mute: false,
            });
            e.send(Cmd::SetSolo {
                strip: 1,
                solo: false,
            });
            rig.settle(250);
            e.snapshot();
        }
    }
    e.stop();
    clear_config();
}

#[test]
#[ignore = "private test daemon only"]
fn duplicate_sessions_and_hidden_window_do_not_leave_routes() {
    use lm_protocol::{studio::Effect, EngineCommand};
    let (rig, mut e, a, b) = studio_rig();
    let listen = || Studio::Listen {
        source: b.id,
        output: a.id,
    };
    let echo = || Studio::Return {
        effect: Effect::Echo,
        inputs: vec![1],
        outputs: vec![b.id],
        level: -18,
    };
    let playback = || Local::Play {
        outputs: vec![a.id],
        gain: -18,
        pcm: vec![0; 192000 * 3].into(),
    };
    let direct = |on| EngineCommand::SetRoute {
        strip: 1,
        bus: a.id,
        on,
    };
    e.send(direct(true));
    assert!(e.studio(listen()).unwrap_err().contains("duplicate"));
    e.send(direct(false));
    for hidden in [false, true] {
        e.studio(listen()).unwrap();
        e.studio(echo()).unwrap();
        e.local(playback()).unwrap();
        rig.settle(550);
        let count = rig.state.borrow().session_nodes_seen;
        assert!(count > 0);
        assert_eq!(e.studio(listen()).unwrap_err(), "Stop listen first");
        assert_eq!(e.studio(echo()).unwrap_err(), "Stop echo first");
        assert_eq!(e.local(playback()).unwrap_err(), "Stop play first");
        rig.settle(250);
        assert_eq!(rig.state.borrow().session_nodes_seen, count);
        let stale = e.state.studio.generation;
        if hidden {
            e.send(EngineCommand::Hidden);
        } else {
            e.studio(Studio::StopAll).unwrap();
        }
        rig.settle(550);
        e.snapshot();
        assert_ne!(e.state.studio.generation, stale);
        assert!(e.state.studio.sessions.is_empty());
        assert!(rig.node_names_starting_with("lm.session.").is_empty());
    }
    e.stop();
    clear_config();
}

#[test]
#[ignore = "private test daemon only"]
fn removed_channel_retires_pads_even_when_its_id_returns() {
    use lm_protocol::EngineCommand;
    let (rig, mut e, _, b) = studio_rig();
    let name = String::from("Old mix");
    e.studio(Studio::SavePad { name: name.clone() }).unwrap();
    e.send(EngineCommand::RemoveBus { bus: b.id });
    e.send(EngineCommand::AddBus { hardware: false });
    rig.settle(800);
    e.snapshot();
    assert!(e.state.buses.iter().any(|bus| bus.id == b.id));
    assert!(e.state.studio.settings.pads[0].retired);
    assert!(e.studio(Studio::RunPad { name: name.clone() }).is_err());
    assert!(
        lm_engine::persist::load_profile("Default")
            .unwrap()
            .studio
            .pads[0]
            .retired
    );
    e.studio(Studio::DeletePad { name }).unwrap();
    assert!(e.state.studio.settings.pads.is_empty());
    e.stop();
    clear_config();
}

#[test]
#[ignore = "private test server only"]
fn exact_output_avoids_fallback_even_after_a_restart() {
    use lm_protocol::EngineCommand;
    let (mut rig, mut e, a, b) = studio_rig();
    let headset = "alsa_output.lm-switch.analog-stereo";
    let speaker = "alsa_output.lm-switch.analog-surround-40";
    let primary = test_sink(&rig, headset, "FL,FR");
    let _fallback = sink_with_ports(&rig, speaker, "FL,FR", true);
    let out = rig.tap("fallback", speaker);
    rig.settle(300);
    e.send(EngineCommand::SetBusTarget {
        bus: a.id,
        hw_key: headset.into(),
        channels: None,
    });
    e.send(EngineCommand::SetRoute {
        strip: 1,
        bus: a.id,
        on: true,
    });
    rig.settle(750);
    e.snapshot();
    assert_eq!(rig.link_count(&a.tap_node(), headset), 2);
    assert!(e
        .studio(Studio::ExactOutput {
            bus: b.id,
            on: true
        })
        .is_err());
    e.studio(Studio::ExactOutput {
        bus: a.id,
        on: true,
    })
    .unwrap();
    drop(primary);
    rig.settle(450);
    e.stop();
    rig.settle(300);
    let mut e = RunningEngine::start();
    rig.settle(800);
    e.snapshot();
    assert_eq!(e.state.studio.settings.exact_outputs, [a.id]);
    assert_eq!(rig.link_count(&a.tap_node(), speaker), 0);
    assert!(!rig
        .state
        .borrow()
        .seen_routes
        .contains(&(a.tap_node(), speaker.into())));
    assert!(
        out.drain()[0] < -70.,
        "the replacement port received private audio"
    );
    let back = test_sink(&rig, headset, "FL,FR");
    rig.settle(550);
    assert_eq!(rig.link_count(&a.tap_node(), headset), 2);
    drop(back);
    rig.settle(350);
    assert_eq!(rig.link_count(&a.tap_node(), speaker), 0);
    // A queued change from before the disconnect cannot unpin this bus.
    assert!(e.studio(Studio::ExactOutput { bus: a.id, on: false }).is_err());
    assert_eq!(e.state.studio.settings.exact_outputs, [a.id]);
    // Positive control. With the preference cleared, the ordinary heuristic
    // recognizes the surviving same-card port and the tone becomes audible.
    e.studio(Studio::ExactOutput {
        bus: a.id,
        on: false,
    })
    .unwrap();
    rig.settle(500);
    assert_eq!(rig.link_count(&a.tap_node(), speaker), 2);
    assert!((rig.measure(&out, 300)[0] + 20.).abs() < 1.);
    e.stop();
    clear_config();
}
