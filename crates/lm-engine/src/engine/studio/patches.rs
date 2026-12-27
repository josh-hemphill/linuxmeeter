//! Session-only graph attachments. Unique endpoints stop a replacement
//! module from inheriting a still-pending route from an earlier instance.
use super::*;
use crate::studio_audio::Player;
use lm_protocol::studio::Effect;
use serde_json::json;
use std::{fs::File, net::Ipv4Addr, os::fd::AsRawFd};

type Edge = (String, String);
pub(in crate::engine) struct Patch {
    edges: Vec<Edge>,
    module: Option<LoadedModule>,
    _impulse: Option<Arc<File>>,
    receiver: Option<crate::vban::Receiver>,
    player: Option<Player>,
    ready: bool,
    started: Instant,
    pub(in crate::engine) endpoint: String,
}

impl Patch {
    fn new(endpoint: String) -> Self {
        Self {
            edges: vec![],
            module: None,
            _impulse: None,
            receiver: None,
            player: None,
            ready: false,
            started: Instant::now(),
            endpoint,
        }
    }
    fn linked(&self, model: &GraphModel) -> bool {
        !self.edges.is_empty()
            && self.edges.iter().all(|(from, to)| {
                let (Some(a), Some(b)) = (model.node_by_name(from), model.node_by_name(to)) else {
                    return false;
                };
                model
                    .links
                    .values()
                    .filter(|l| l.output_node == a.id && l.input_node == b.id)
                    .count()
                    >= 2
            })
    }
}

fn endpoint() -> String {
    format!("lm.session.{}", next_id())
}

fn ip(s: &str) -> Result<Ipv4Addr, String> {
    let a: Ipv4Addr = s.parse().map_err(|_| "Use a numeric IPv4 address")?;
    if !(a.is_loopback() || a.is_private()) || matches!(a.octets()[3], 0 | 255) {
        return Err("Choose a private LAN or loopback host".into());
    }
    Ok(a)
}

fn validate_network(host: &str, port: u16, name: &str) -> Result<Ipv4Addr, String> {
    if port < 1024
        || name.is_empty()
        || name.len() > 16
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    {
        return Err(
            "Use port 1024–65535 and a 1–16 character stream name with letters, digits, _ or -"
                .into(),
        );
    }
    ip(host)
}

fn wet_graph(effect: Option<Effect>, gain: f32, impulse: Option<&File>) -> serde_json::Value {
    let mut nodes = vec![];
    let mut links = vec![];
    let mut inputs = vec![];
    let mut outputs = vec![];
    for ch in 0..2 {
        let pre = format!("pre{ch}");
        nodes.push(json!({"type":"builtin","name":pre,"label":"mixer","control":{"Gain 1":gain}}));
        inputs.push(format!("{pre}:In 1"));
        let src = format!("{pre}:Out");
        match effect {
            None => outputs.push(src),
            Some(Effect::Echo) => {
                let sum = format!("echo{ch}");
                nodes.push(json!({"type":"builtin","name":sum,"label":"mixer","control":{"Gain 1":0.55,"Gain 2":0.28,"Gain 3":0.14}}));
                for tap in 1..=3 {
                    let name = format!("d{ch}_{tap}");
                    nodes.push(json!({"type":"builtin","label":"delay","name":name,"config":{"max-delay":1.0},
                        "control":{"Delay (s)":0.16*tap as f32}}));
                    links.extend([
                        json!({"output":src,"input":format!("{name}:In")}),
                        json!({"output":format!("{name}:Out"),"input":format!("{sum}:In {tap}")}),
                    ]);
                }
                outputs.push(format!("{sum}:Out"));
            }
            Some(Effect::Room) => {
                let name = format!("room{ch}");
                let fd = impulse.expect("prepared room impulse").as_raw_fd();
                nodes.push(json!({"type":"builtin","label":"convolver","name":name,
                    "config":{"filename":format!("/proc/self/fd/{fd}"),"channel":ch,"blocksize":128}}));
                links.push(json!({"output":src,"input":format!("{name}:In")}));
                outputs.push(format!("{name}:Out"));
            }
        }
    }
    json!({"inputs":inputs,"outputs":outputs,"nodes":nodes,"links":links})
}

impl Engine {
    pub(in crate::engine) fn chosen_bus(&self, id: BusId) -> Result<&BusState, String> {
        self.app
            .buses
            .iter()
            .find(|b| {
                b.id == id
                    && b.online
                    && self.model.node_by_name(&b.in_node()).is_some()
                    && self.model.node_by_name(&b.tap_node()).is_some()
            })
            .ok_or_else(|| format!("{id:?} is offline"))
    }

    fn destination(&self, id: BusId) -> Result<String, String> {
        let b = self.chosen_bus(id)?;
        if id.is_hardware()
            && !self
                .bus_outputs
                .get(&id)
                .is_some_and(|r| Some(&r.input) == b.target_hw_key.as_ref())
        {
            return Err(format!("Assign a connected device to {id:?}"));
        }
        Ok(b.in_node())
    }

    fn targets(&self, ids: &[BusId]) -> Result<Vec<String>, String> {
        if ids.is_empty() || ids.len() > 8 || ids.iter().collect::<HashSet<_>>().len() != ids.len()
        {
            return Err("Choose distinct destinations".into());
        }
        ids.iter().map(|&b| self.destination(b)).collect()
    }

    fn load(&self, kind: &str, args: serde_json::Value) -> Result<LoadedModule, String> {
        LoadedModule::load(&self.context, kind, &args.to_string())
            .map_err(|e| format!("{kind} unavailable: {e}"))
    }

    pub(in crate::engine) fn processor(
        &self,
        src: Vec<String>,
        dst: Vec<String>,
        effect: Option<Effect>,
        gain: f32,
        impulse: Option<Arc<File>>,
    ) -> Result<Patch, String> {
        let name = endpoint();
        let props = |name: String| {
            json!({"node.name":name,"node.autoconnect":false,"node.virtual":true,
            "node.dont-reconnect":true,"state.restore-props":false,"audio.position":["FL","FR"]})
        };
        let input = format!("{name}.in");
        let output = format!("{name}.out");
        let mut patch = Patch::new(output.clone());
        patch.module = Some(self.load(
            "libpipewire-module-filter-chain",
            json!({
                "node.description":"LinuxMeeter session",
                "filter.graph":wet_graph(effect,gain,impulse.as_deref()),
                "capture.props":props(input.clone()),"playback.props":props(output.clone())
            }),
        )?);
        patch._impulse = impulse;
        patch
            .edges
            .extend(src.into_iter().map(|s| (s, input.clone())));
        patch
            .edges
            .extend(dst.into_iter().map(|d| (output.clone(), d)));
        Ok(patch)
    }

    pub(in crate::engine) fn attach(&mut self, key: &str, patch: Patch, summary: String) {
        for (from, to) in &patch.edges {
            if let Some(bus) = self
                .app
                .buses
                .iter()
                .find(|b| b.id.is_hardware() && b.in_node() == *to)
            {
                self.studio.pinned.insert(bus.id);
            }
            self.links.set_route(from, to, true)
        }
        self.studio.patches.insert(key.into(), patch);
        self.app.studio.sessions.insert(key.into(), summary);
        self.reconcile();
    }

    pub(in crate::engine) fn stop_patch(&mut self, key: &str) {
        if let Some(patch) = self.studio.patches.remove(key) {
            for (from, to) in &patch.edges {
                self.links.set_route(from, to, false)
            }
            self.app.studio.sessions.remove(key);
            self.links.reconcile(&self.core, &self.model);
        }
    }

    pub(super) fn stop_patches(&mut self) {
        for key in self.studio.patches.keys().cloned().collect::<Vec<_>>() {
            if key != "mix" {
                self.stop_patch(&key)
            }
        }
    }

    pub(in crate::engine) fn close_returns(&mut self) {
        for key in ["echo", "room", "listen"] {
            self.stop_patch(key)
        }
    }

    pub(super) fn patch_tick(&mut self) {
        let mut ended = vec![];
        for (key, p) in &mut self.studio.patches {
            let online = p.linked(&self.model);
            let gone = p.module.as_ref().is_some_and(|m| !m.is_alive());
            if let Some(rx) = &mut p.receiver {
                if rx.tick(online).is_err() {
                    ended.push((key.clone(), "socket failed"));
                    continue;
                }
            }
            if let Some(player) = &p.player {
                if player.done.load(Ordering::Acquire) {
                    ended.push((key.clone(), "finished"));
                    continue;
                }
                player.ready.store(online, Ordering::Release);
            }
            if gone
                || (!online
                    && !p.edges.is_empty()
                    && (p.ready || p.started.elapsed() > Duration::from_secs(3)))
            {
                ended.push((key.clone(), "lost its audio connection"));
            }
            p.ready |= online;
        }
        for (key, reason) in ended {
            if key == "mix" {
                if let Some(recording) = &self.recording {
                    recording.input_failed();
                }
                self.stop_recording()
            } else {
                self.stop_patch(&key)
            }
            self.app.studio.notice = Some(format!("{key} {reason}"));
            self.send_state();
        }
    }

    fn check_slot(&self, key: &str) -> Result<(), String> {
        if self.studio.patches.contains_key(key) {
            return Err(format!("Stop {key} first"));
        }
        Ok(())
    }

    pub(super) fn patch_command(&mut self, request: Request) -> Result<(), String> {
        use Action::*;
        let mut impulse = None;
        let request = match request {
            Request::Room { action, file } => {
                impulse = Some(file);
                Request::Action(action)
            }
            other => other,
        };
        let (key, patch, label) = match request {
            Request::Action(Stop { session }) => {
                if session == "mix" {
                    return Err("Use Stop recording".into());
                }
                self.stop_patch(&session);
                return Ok(());
            }
            Request::Action(Listen { source, output }) => {
                self.check_slot("listen")?;
                if source.is_hardware() || !output.is_hardware() {
                    return Err("Listen requires B to A".into());
                }
                let src = self.chosen_bus(source)?.tap_node();
                let dst = self.destination(output)?;
                if self.app.strips.iter().any(|s| {
                    s.routes.get(&source) == Some(&true) && s.routes.get(&output) == Some(&true)
                }) {
                    return Err("Remove duplicate direct sends before listening".into());
                }
                (
                    "listen",
                    self.processor(vec![src], vec![dst], None, 0.25, None)?,
                    format!("{source:?} → {output:?} (−12 dB)"),
                )
            }
            Request::Action(Return {
                effect,
                inputs,
                outputs,
                level,
            }) => {
                if !(-60..=0).contains(&level)
                    || inputs.is_empty()
                    || inputs.len() > 16
                    || inputs.iter().collect::<HashSet<_>>().len() != inputs.len()
                    || (effect == Effect::Room && impulse.is_none())
                {
                    return Err("Choose inputs and a return level between −60 and 0 dB".into());
                }
                let dest = self.targets(&outputs)?;
                let mut src = vec![];
                for id in &inputs {
                    let s = self
                        .app
                        .strips
                        .iter()
                        .find(|s| s.id == *id && s.online)
                        .ok_or("Offline send")?;
                    if self.app.studio.settings.talk.contains(id)
                        || outputs.iter().any(|b| s.routes.get(b) != Some(&true))
                    {
                        return Err(
                            "Only directly routed inputs without a talk gate may feed this return"
                                .into(),
                        );
                    }
                    src.push(s.out_node());
                }
                let gain = params::db_to_linear(level as f32) / src.len() as f32;
                let key = if effect == Effect::Echo {
                    "echo"
                } else {
                    "room"
                };
                self.check_slot(key)?;
                (
                    key,
                    self.processor(src, dest, Some(effect), gain, impulse)?,
                    format!("Inputs {inputs:?} → {outputs:?} · {level} dB"),
                )
            }
            Request::Play { pcm, outputs, gain } => {
                self.check_slot("play")?;
                if !(-60..=0).contains(&gain) {
                    return Err("Invalid playback gain".into());
                }
                let dst = self.targets(&outputs)?;
                let name = endpoint();
                let mut p = Patch::new(name.clone());
                p.player = Some(Player::open(
                    self.core.clone(),
                    &name,
                    pcm,
                    params::db_to_linear(gain as f32),
                )?);
                p.edges = dst.into_iter().map(|d| (name.clone(), d)).collect();
                ("play", p, format!("WAV → {outputs:?} · {gain} dB"))
            }
            Request::Action(Send {
                bus,
                address,
                port,
                name,
            }) => {
                let host = validate_network(&address, port, &name)?;
                let source = self.chosen_bus(bus)?.tap_node();
                if self.studio.patches.contains_key("send")
                    || self.studio.patches.contains_key("receive")
                {
                    return Err("Stop the other network session first".into());
                }
                let mut p = Patch::new(endpoint());
                p.module=Some(self.load("libpipewire-module-vban-send",json!({
                    "destination.ip":host.to_string(),"destination.port":port,"sess.name":name,"sess.media":"audio",
                    "audio.channels":2,"audio.position":["FL","FR"],"audio.rate":48000,"audio.format":"S16LE",
                    "stream.props":{"node.name":p.endpoint,"node.autoconnect":false,"node.virtual":true,
                    "media.class":"Stream/Input/Audio","node.dont-reconnect":true}
                }))?);
                p.edges.push((source, p.endpoint.clone()));
                ("send", p, format!("{bus:?} → {host}:{port} · {name}"))
            }
            Request::Action(Receive {
                sender,
                listen,
                port,
                name,
            }) => {
                let host = validate_network(&sender, port, &name)?;
                let local = ip(&listen)?;
                if self.studio.patches.contains_key("receive")
                    || self.studio.patches.contains_key("send")
                {
                    return Err("Stop the other network session first".into());
                }
                let mut p = Patch::new(endpoint());
                let receiver = crate::vban::Receiver::open(local, port, host, &name)
                    .map_err(|e| e.to_string())?;
                p.player = Some(Player::receiver(
                    self.core.clone(),
                    &p.endpoint,
                    receiver.ring.clone(),
                )?);
                p.receiver = Some(receiver);
                (
                    "receive",
                    p,
                    format!("Listening on {local}:{port} for {host} · {name} · unrouted"),
                )
            }
            Request::Action(RouteReceiver { output }) => {
                let dst = output.map(|b| self.destination(b)).transpose()?;
                let p = self
                    .studio
                    .patches
                    .get_mut("receive")
                    .ok_or("Start a receiver first")?;
                if dst.is_some() && self.model.node_by_name(&p.endpoint).is_none() {
                    return Err("Waiting for a matching network stream".into());
                }
                if let Some(player) = &p.player {
                    player.ready.store(false, Ordering::Release);
                }
                if let Some(rx) = &mut p.receiver {
                    rx.tick(false).map_err(|e| e.to_string())?;
                }
                for (from, to) in p.edges.drain(..) {
                    self.links.set_route(&from, &to, false)
                }
                let label = self.app.studio.sessions.get_mut("receive").unwrap();
                label.truncate(label.rfind(" · ").unwrap_or(label.len()));
                p.ready = false;
                p.started = Instant::now();
                if let (Some(d), Some(id)) = (dst, output) {
                    if id.is_hardware() {
                        self.studio.pinned.insert(id);
                    }
                    self.links.set_route(&p.endpoint, &d, true);
                    p.edges.push((p.endpoint.clone(), d));
                    label.push_str(&format!(" · → {id:?}"));
                } else {
                    label.push_str(" · unrouted")
                }
                self.reconcile();
                return Ok(());
            }
            _ => return Err("Invalid local action".into()),
        };
        debug_assert!(!self.studio.patches.contains_key(key));
        self.app.studio.notice = None;
        self.attach(key, patch, label);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_numeric_hosts_and_literal_stream_names_only() {
        for host in [
            "224.0.0.1",
            "0.0.0.0",
            "10.0.0.255",
            "example.com",
            "8.8.8.8",
        ] {
            assert!(validate_network(host, 6980, "Voice").is_err());
        }
        assert!(validate_network("127.0.0.1", 6980, "~.*").is_err());
        assert!(validate_network("127.0.0.1", 6980, "Voice").is_ok());
    }
}
