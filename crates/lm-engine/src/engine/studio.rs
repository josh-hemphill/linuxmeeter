//! Local commands run on the engine control loop. No file or network
//! capability is deserializable from a profile or the phone protocol.
use super::*;
use lm_protocol::studio::{Action, Input, Pad, Request};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

mod patches;
use patches::Patch;

#[derive(Default)]
pub(super) struct Runtime {
    // The final bus can still contain delayed or queued session audio after
    // a patch stops. It must not follow a same-card replacement device.
    pub(super) pinned: HashSet<BusId>,
    lease: Option<(u32, Instant)>,
    patches: HashMap<String, Patch>,
}

pub(super) fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn name_ok(s: &str) -> bool {
    lm_protocol::clean_profile_name(s).as_deref() == Some(s)
}

impl Engine {
    pub(super) fn release(&mut self) {
        self.studio.lease = None;
        if self.app.studio.transmitting {
            self.app.studio.transmitting = false;
            self.apply_strip_mutes();
            if self.built {
                self.sync_input_routes();
            }
        }
    }

    pub(super) fn reset_studio(&mut self) {
        self.stop_patches();
        self.release();
        self.app.studio.generation = next_id();
    }

    pub(super) fn studio_tick(&mut self) {
        if self
            .studio
            .lease
            .is_some_and(|(_, deadline)| Instant::now() >= deadline)
        {
            self.release();
            self.send_state();
        }
        self.patch_tick();
    }

    pub(super) fn studio_lost(&mut self, name: &str) {
        if self
            .app
            .strips
            .iter()
            .any(|s| s.hw_key.as_deref() == Some(name) || s.control_node() == name)
            || self.app.buses.iter().any(|b| {
                b.target_hw_key.as_deref() == Some(name)
                    || b.tap_node() == name
                    || b.in_node() == name
            })
        {
            if self.app.buses.iter().any(|b| {
                self.studio.pinned.contains(&b.id) && b.target_hw_key.as_deref() == Some(name)
            }) {
                self.app.studio.notice = Some(
                    "Session output disconnected. Reconnect it or choose another output.".into(),
                );
            }
            self.reset_studio();
            self.send_state();
        }
    }

    fn pad(&self, name: String) -> Pad {
        Pad {
            name,
            retired: false,
            buses: self.app.buses.iter().map(|b| b.id).collect(),
            inputs: self
                .app
                .strips
                .iter()
                .map(|s| Input {
                    id: s.id,
                    label: s.label.clone(),
                    kind: s.kind,
                    mute: s.mute,
                    solo: s.solo,
                    gain: s.gain_db.clamp(-72., 12.),
                    routes: self
                        .app
                        .buses
                        .iter()
                        .filter(|b| s.routes.get(&b.id) == Some(&true))
                        .map(|b| b.id)
                        .collect(),
                })
                .collect(),
        }
    }

    fn run_pad(&mut self, name: &str) -> Result<(), String> {
        let pad = self
            .app
            .studio
            .settings
            .pads
            .iter()
            .find(|p| p.name == name)
            .ok_or("Unknown pad")?
            .clone();
        let buses: Vec<_> = self.app.buses.iter().map(|b| b.id).collect();
        if pad.retired
            || pad.buses != buses
            || pad.inputs.len() != self.app.strips.len()
            || pad.inputs.iter().zip(&self.app.strips).any(|(i, s)| {
                i.id != s.id
                    || i.kind != s.kind
                    || i.label != s.label
                    || !i.gain.is_finite()
                    || !(-72.0..=12.0).contains(&i.gain)
                    || i.routes.iter().any(|b| !buses.contains(b))
            })
        {
            return Err("Layout or gain no longer matches this pad. Capture it again.".into());
        }
        self.release();
        self.stop_patches();
        // Phase one only removes sends. Do not expose a new destination
        // until all exclusions and new solo/mute controls have been sent.
        for (s, i) in self.app.strips.iter_mut().zip(&pad.inputs) {
            s.routes.retain(|b, _| i.routes.contains(b));
            s.mute = i.mute || (s.kind == StripKind::Hardware && s.mute);
            s.solo = i.solo;
            s.gain_db = i.gain;
        }
        self.sync_input_routes();
        self.apply_strip_mutes();
        for i in &pad.inputs {
            self.apply_gain(Target::Strip { strip: i.id });
        }
        for (s, i) in self.app.strips.iter_mut().zip(&pad.inputs) {
            s.routes = buses.iter().map(|b| (*b, i.routes.contains(b))).collect();
        }
        self.sync_input_routes();
        Ok(())
    }

    pub(super) fn studio_command(
        &mut self,
        generation: u64,
        request: Request,
    ) -> Result<(), String> {
        use Action::*;
        if generation != self.app.studio.generation {
            return Err("Mixer changed. Choose the channels again.".into());
        }
        match request {
            Request::Action(Rename { from, to }) => {
                if self.app.studio.exact || !name_ok(&from) || !name_ok(&to) || from == to {
                    return Err("Choose a new valid profile name outside preview mode.".into());
                }
                self.save_now();
                let active = self.app.profile_name == from;
                crate::persist::rename_profile(&from, &to, active).map_err(|e| e.to_string())?;
                if active {
                    self.app.profile_name = to;
                }
            }
            Request::Action(Exact { name }) => {
                if !name_ok(&name) {
                    return Err("Invalid profile".into());
                }
                if self.app.profile_name != name {
                    self.save_now();
                }
                let p = crate::persist::preview(&name).map_err(|e| e.to_string())?;
                self.app.studio.exact = true;
                self.apply_profile(name, p);
                return Ok(());
            }
            Request::Action(SavePad { name }) => {
                if !name_ok(&name)
                    || self.app.studio.settings.pads.len() >= 8
                    || self.app.studio.settings.pads.iter().any(|p| p.name == name)
                {
                    return Err("Use a unique name. Up to eight pads per profile.".into());
                }
                let pad = self.pad(name);
                self.app.studio.settings.pads.push(pad);
            }
            Request::Action(DeletePad { name }) => {
                self.app.studio.settings.pads.retain(|p| p.name != name)
            }
            Request::Action(RunPad { name }) => self.run_pad(&name)?,
            Request::Action(Arm { strip, on }) => {
                if !self
                    .app
                    .strips
                    .iter()
                    .any(|s| s.id == strip && s.kind == StripKind::Hardware)
                {
                    return Err("Choose a hardware mic".into());
                }
                self.reset_studio();
                let ids = &mut self.app.studio.settings.talk;
                ids.retain(|&i| i != strip);
                if on {
                    ids.push(strip)
                } else if let Some(s) = self.app.strips.iter_mut().find(|s| s.id == strip) {
                    // Leaving hold-to-talk must never open a live mic.
                    s.mute = true;
                }
                self.apply_strip_mutes();
                self.sync_input_routes();
            }
            Request::Action(Press { token }) => {
                if self.app.studio.settings.talk.is_empty()
                    || self.studio.lease.is_some()
                    || self
                        .app
                        .strips
                        .iter()
                        .any(|s| self.app.studio.settings.talk.contains(&s.id) && !s.online)
                {
                    return Err("Check armed microphone availability".into());
                }
                self.studio.lease = Some((token, Instant::now() + Duration::from_millis(400)));
                self.app.studio.transmitting = true;
                self.apply_strip_mutes();
                self.sync_input_routes();
            }
            Request::Action(Renew { token }) => {
                if let Some((current, deadline)) = &mut self.studio.lease {
                    if *current == token && Instant::now() < *deadline {
                        *deadline = Instant::now() + Duration::from_millis(400);
                        return Ok(());
                    }
                }
                return Err("Talk expired. Release and press again.".into());
            }
            Request::Action(Release) => self.release(),
            Request::Action(Gain { target, db }) => {
                let valid = match target {
                    Target::Strip { strip } => self.app.strips.iter().any(|s| s.id == strip),
                    Target::Bus { bus } => self.app.buses.iter().any(|b| b.id == bus),
                };
                if !valid || !db.is_finite() || !(-72.0..=12.0).contains(&db) {
                    return Err("Invalid gain or target".into());
                }
                self.handle(EngineCommand::SetGain { target, db });
            }
            Request::Action(Route { strip, bus, on }) => {
                if !self.app.strips.iter().any(|s| s.id == strip)
                    || !self.app.buses.iter().any(|b| b.id == bus)
                {
                    return Err("Missing strip or bus".into());
                }
                self.handle(EngineCommand::SetRoute { strip, bus, on });
                return Ok(());
            }
            Request::Action(Solo { strip, on }) => {
                if !self.app.strips.iter().any(|s| s.id == strip) {
                    return Err("Missing input".into());
                }
                self.handle(EngineCommand::SetSolo { strip, solo: on });
                return Ok(());
            }
            Request::Action(StopAll) => self.reset_studio(),
            Request::Action(ExactOutput { bus, on }) => {
                if !bus.is_hardware() || !self.app.buses.iter().any(|b| b.id == bus) {
                    return Err("Choose a hardware output".into());
                }
                let exact = &mut self.app.studio.settings.exact_outputs;
                exact.retain(|&id| id != bus);
                if on {
                    exact.push(bus);
                }
                // Session pins remain in force even if this preference is cleared.
                self.reconcile();
                self.save_now();
            }
            Request::Action(Delay { bus, ms }) => {
                if ms > 500 || !self.app.buses.iter().any(|b| b.id == bus) {
                    return Err("Choose a bus and 0–500 ms".into());
                }
                let delays = &mut self.app.studio.settings.delays;
                if ms == 0 {
                    delays.remove(&bus);
                } else {
                    delays.insert(bus, ms);
                }
                self.reload_bus(bus);
                self.sync_online();
            }
            Request::Action(Deess { strip, on }) => {
                if !self.app.strips.iter().any(|s| s.id == strip) {
                    return Err("Missing input".into());
                }
                let ids = &mut self.app.studio.settings.deess;
                ids.retain(|&i| i != strip);
                if on {
                    ids.push(strip);
                }
                self.reload_strip(strip);
                self.sync_online();
            }
            other => self.patch_command(other)?,
        }
        self.send_state();
        Ok(())
    }
}
