//! Actual WirePlumber moves on a throwaway graph, with no hardware monitors.
use lm_engine::engine::{spawn, EngineHandle};
use lm_protocol::{AppState, EngineCommand, EngineEvent};
use std::{
    fs::File,
    process::{Child, Command},
    time::{Duration, Instant},
};

struct Playback(Child);

impl Playback {
    fn new(name: &str) -> Self {
        // Turn off WirePlumber's own saved target to exercise our rule.
        let props = format!(
            "{{ node.name = {name} application.name = {name} state.restore-target = false }}"
        );
        Self(
            Command::new("pw-cat")
                .args(["--playback", "--raw", "--properties", &props, "-"])
                .stdin(File::open("/dev/zero").unwrap())
                .spawn()
                .unwrap(),
        )
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn send(engine: &EngineHandle, cmd: EngineCommand) {
    assert!(engine.cmd_tx.send(cmd).is_ok());
}

fn wait(engine: &EngineHandle, condition: impl Fn(&AppState) -> bool) -> AppState {
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut apps = vec![];
    loop {
        assert!(
            Instant::now() < deadline,
            "no matching state, last apps {apps:?}"
        );
        let event = engine
            .evt_rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| panic!("timed out, last apps {apps:?}"));
        if let EngineEvent::State(state) = event {
            if condition(&state) {
                return *state;
            }
            apps = state.apps;
        }
    }
}

fn linked(engine: &EngineHandle, app: &str, dest: &str) {
    wait(engine, |state| {
        state
            .apps
            .iter()
            .any(|a| a.name == app && a.playing && a.targets == [dest])
    });
}

#[test]
#[ignore = "run with make test-policy"]
fn policy_moves_streams_on_assignment_reopen_restart_and_forget() {
    assert_eq!(std::env::var("LM_TEST_DAEMON").as_deref(), Ok("1"));
    assert_eq!(std::env::var("LM_TEST_POLICY").as_deref(), Ok("1"));
    assert_eq!(std::env::var("PIPEWIRE_REMOTE").as_deref(), Ok("lm-test"));
    let engine = spawn();
    let strips = wait(&engine, |s| {
        s.strips.iter().any(|x| x.label == "Music" && x.online)
    })
    .strips;
    let music = strips.iter().find(|x| x.label == "Music").unwrap();
    send(&engine, EngineCommand::SetDefaultOutput { on: true });
    let _other = Playback::new("Unmanaged");
    let app = "TestClips";
    let first = Playback::new(app);
    linked(&engine, app, "System");
    send(
        &engine,
        EngineCommand::SetAppStrip {
            app: app.into(),
            strip: Some(music.id),
        },
    );
    linked(&engine, app, "Music");

    let duplicate = Playback::new(app);
    wait(&engine, |s| {
        s.apps
            .iter()
            .any(|a| a.name == app && a.streams == 2 && a.on_strip == 2 && a.targets == ["Music"])
    });
    drop(duplicate);
    wait(&engine, |s| {
        s.apps
            .iter()
            .any(|a| a.name == app && a.streams == 1 && a.on_strip == 1)
    });
    drop(first);
    wait(&engine, |s| {
        s.apps.iter().any(|a| a.name == app && !a.playing)
    });
    let start = Instant::now();
    let _second = Playback::new(app);
    // Observe first-link timing for diagnostics. Scheduling and policy
    // order vary, so only assert the assignment and its stable destination.
    let mut initial = None;
    loop {
        let (reply, result) = std::sync::mpsc::channel();
        send(&engine, EngineCommand::Snapshot { reply });
        let state = result.recv_timeout(Duration::from_secs(2)).unwrap();
        if let Some((_, dest)) = state.studio.links.iter().find(|(from, _)| from == app) {
            initial.get_or_insert_with(|| dest.clone());
            if dest == &music.node_base() {
                break;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "no link to Music, {:?}",
            state.apps
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    println!(
        "Reopen first observed {initial:?}, assigned sink {} reached after {:?}",
        music.node_base(),
        start.elapsed()
    );
    linked(&engine, app, "Music");
    send(&engine, EngineCommand::Shutdown);
    engine
        .finished
        .recv_timeout(Duration::from_secs(5))
        .unwrap();

    let engine = spawn();
    linked(&engine, app, "Music");
    send(
        &engine,
        EngineCommand::SetAppStrip {
            app: app.into(),
            strip: None,
        },
    );
    linked(&engine, app, "System");
    send(&engine, EngineCommand::RequestState);
    linked(&engine, "Unmanaged", "System");
    send(&engine, EngineCommand::Shutdown);
    engine
        .finished
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
}
