//! Feed a stereo frame counter through the real player into the WAV writer.
//! Stop servicing their shared control loop while the data loop keeps running.
use super::*;
use crate::studio_audio::Player;
use pipewire::{context::ContextRc, link::Link, main_loop::MainLoopRc, properties::properties};

#[test]
#[ignore = "private test server only"]
fn wav_continues_across_a_stalled_control_loop() {
    assert_eq!(std::env::var("LM_TEST_DAEMON").as_deref(), Ok("1"));
    assert_eq!(std::env::var("PIPEWIRE_REMOTE").as_deref(), Ok("lm-test"));
    pipewire::init();
    let ml = MainLoopRc::new(None).unwrap();
    let context = ContextRc::new(&ml, None).unwrap();
    let core = context.connect_rc(None).unwrap();
    let run = |ms| {
        let handle = ml.clone();
        let timer = ml.loop_().add_timer(move |_| handle.quit());
        timer
            .update_timer(Some(Duration::from_millis(ms)), None)
            .into_result()
            .unwrap();
        ml.run();
    };

    let input = "lm.test.counter";
    let samples: Vec<u8> = (0..RATE * 3)
        .flat_map(|n| {
            let v = n as u16;
            (v as u32 | ((!v as u32) << 16)).to_le_bytes()
        })
        .collect();
    let player = Player::open(core.clone(), input, samples.into(), 1.0).unwrap();
    let path = crate::persist::config_dir().join("stall.wav");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut rec = Recording::start(core.clone(), input.into(), path.clone()).unwrap();
    run(250);
    let _links = ["FL", "FR"].map(|ch| {
        core.create_object::<Link>(
            "link-factory",
            &properties! {
                "link.output.node" => input,
                "link.output.port" => format!("output_{ch}"),
                "link.input.node" => "lm.meter.record",
                "link.input.port" => format!("input_{ch}"),
                "object.linger" => "false"
            },
        )
        .unwrap()
    });
    run(300);
    player.ready.store(true, Release);
    run(200);
    let before = rec.queue.written.load(Acquire);
    assert!(before > 0, "no recording link");
    thread::sleep(Duration::from_millis(500));
    let captured = rec.queue.written.load(Acquire) - before;
    run(200);
    rec.finish().unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(
        captured >= RATE as usize * 4 / 10,
        "only {captured} frames during stall"
    );
    assert_eq!(&bytes[..44], &header((bytes.len() - 44) as u32));
    let frames = bytes[44..].as_chunks::<4>().0;
    let start = frames.iter().position(|f| *f != [0; 4]).expect("playback");
    assert!(frames.len() - start > captured);
    for (i, chunk) in frames[start..].iter().enumerate() {
        let left = u16::from_le_bytes([chunk[0], chunk[1]]);
        let right = u16::from_le_bytes([chunk[2], chunk[3]]);
        assert_eq!((left, right), (i as u16, !(i as u16)), "frame {i}");
    }
    println!(
        "Captured {captured} frames during 500 ms stall, verified {} stereo frames",
        frames.len() - start
    );
}
