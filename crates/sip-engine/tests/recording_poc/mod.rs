use super::*;
use std::{f64::consts::TAU, os::unix::fs::symlink};

fn install_filter(peer: &Peer) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/voipy_record_poc.c");
    let dir = peer.config.path();
    let modules = dir.join("modules");
    fs::create_dir(&modules).unwrap();
    for module in ["g711", "ausine", "aubridge", "account", "menu", "ctrl_dbus"] {
        let file = format!("{module}.so");
        symlink(
            Path::new("/usr/lib/baresip/modules").join(&file),
            modules.join(file),
        )
        .unwrap();
    }
    let pkg = std::process::Command::new("pkg-config")
        .args(["--cflags", "libre"])
        .output()
        .unwrap();
    assert!(
        pkg.status.success(),
        "pkg-config could not locate libre headers"
    );
    assert!(
        std::process::Command::new("cc")
            .args([
                "-std=gnu11",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-fPIC",
                "-shared",
                "-pthread"
            ])
            .args(std::str::from_utf8(&pkg.stdout).unwrap().split_whitespace())
            .arg(&source)
            .arg("-o")
            .arg(modules.join("voipy_record_poc.so"))
            .status()
            .unwrap()
            .success()
    );
    let config = fs::read_to_string(dir.join("config")).unwrap().replace(
        "module_path /usr/lib/baresip/modules",
        &format!("module_path {}", modules.display()),
    );
    fs::write(
        dir.join("config"),
        format!(
            "{config}module voipy_record_poc.so\nvoipy_record_dir {}\n",
            dir.display()
        ),
    )
    .unwrap();
}

fn segment(dir: &Path, id: u32) -> [std::path::PathBuf; 2] {
    ["tx", "rx"].map(|direction| dir.join(format!("{id}-{direction}.pcm.partial")))
}

async fn wait_for_samples(files: &[std::path::PathBuf; 2]) {
    wait_for_new_samples(files, [0; 2]).await;
}

fn track_lengths(files: &[std::path::PathBuf; 2]) -> [u64; 2] {
    files
        .each_ref()
        .map(|file| fs::metadata(file).unwrap().len())
}

async fn wait_for_new_samples(files: &[std::path::PathBuf; 2], offsets: [u64; 2]) {
    ready(async || {
        files
            .iter()
            .zip(offsets)
            .all(|(file, offset)| fs::metadata(file).is_ok_and(|m| m.len() >= offset + 16_000))
            .then_some(())
    })
    .await;
}

fn verify_tone(pcm: &[u8], expected: f64, other: f64) {
    assert!(pcm.len() >= 16_000 && pcm.len().is_multiple_of(2));
    let samples: Vec<_> = pcm
        .chunks_exact(2)
        .rev()
        .take(4000)
        .map(|pair| f64::from(i16::from_le_bytes([pair[0], pair[1]])))
        .collect();
    let amplitude = |hz: f64| {
        let (sin, cos) = samples
            .iter()
            .enumerate()
            .fold((0., 0.), |(sin, cos), (i, sample)| {
                let phase = TAU * hz * i as f64 / 8000.;
                (sin + sample * phase.sin(), cos + sample * phase.cos())
            });
        2. * sin.hypot(cos) / samples.len() as f64
    };
    assert!(
        amplitude(expected) > 100. && amplitude(expected) > 8. * amplitude(other),
        "expected {expected} Hz, got amplitudes {} and {}",
        amplitude(expected),
        amplitude(other)
    );
}

async fn verify_mute(control: &BaresipControl, files: &[std::path::PathBuf; 2]) {
    for muted in [true, false] {
        control
            .invoke(if muted { "mute yes" } else { "mute no" })
            .await
            .unwrap();
        wait_for_new_samples(files, track_lengths(files)).await;

        let [tx, rx] = files.each_ref().map(|file| fs::read(file).unwrap());
        if muted {
            // Use a fresh half-second window, leaving time for in-flight frames to clear.
            assert!(
                tx[tx.len() - 8_000..].iter().all(|&byte| byte == 0),
                "muted transmit recording contained nonzero samples"
            );
        } else {
            verify_tone(&tx, 440., 660.);
        }
        verify_tone(&rx, 660., 440.);
    }
}

async fn verify_hold(
    caller: &BaresipControl,
    callee: &mut BaresipControl,
    files: &[std::path::PathBuf; 2],
) {
    caller.invoke("hold").await.unwrap();
    event(callee, Kind::PeerHold).await;
    // Let the SDP exchange finish and queued receive frames drain before sampling.
    sleep(Duration::from_millis(500)).await;
    let [tx_offset, rx_offset] = track_lengths(files);
    ready(async || (track_lengths(files)[0] >= tx_offset + 16_000).then_some(())).await;
    assert_eq!(
        track_lengths(files)[1],
        rx_offset,
        "receive track grew during hold"
    );
    let tx = fs::read(&files[0]).unwrap();
    verify_tone(&tx[usize::try_from(tx_offset).unwrap()..], 440., 660.);

    caller.invoke("resume").await.unwrap();
    event(callee, Kind::PeerResume).await;
    wait_for_new_samples(files, track_lengths(files)).await;
    verify_tone(&fs::read(&files[0]).unwrap(), 440., 660.);
    verify_tone(&fs::read(&files[1]).unwrap(), 660., 440.);
}

fn verify_segment(files: &[std::path::PathBuf; 2], finalize: bool) {
    for (i, file) in files.iter().enumerate() {
        let pcm = fs::read(file).unwrap();
        let [expected, other] = if i == 0 { [440., 660.] } else { [660., 440.] };
        verify_tone(&pcm, expected, other);
        if finalize {
            let wav = file.with_extension("wav");
            assert!(
                std::process::Command::new("ffmpeg")
                    .args([
                        "-nostdin", "-v", "error", "-n", "-f", "s16le", "-ar", "8000", "-ac", "1",
                        "-i"
                    ])
                    .arg(file)
                    .args(["-c:a", "pcm_s16le"])
                    .arg(&wav)
                    .status()
                    .unwrap()
                    .success()
            );
            let decoded = std::process::Command::new("ffmpeg")
                .args(["-nostdin", "-v", "error", "-i"])
                .arg(wav)
                .args(["-f", "s16le", "-"])
                .output()
                .unwrap();
            assert!(decoded.status.success());
            assert_eq!(decoded.stdout, pcm);
        }
    }
}

async fn verify_receive_disk_full(control: &BaresipControl, files: &[std::path::PathBuf; 2]) {
    assert_eq!(
        control.invoke("voipy_rec_start").await.unwrap().trim(),
        "recording started"
    );
    wait_for_samples(files).await;
    let before = files.each_ref().map(|file| fs::read(file).unwrap());

    assert_eq!(
        control.invoke("voipy_rec_fail_rx").await.unwrap().trim(),
        "receive ENOSPC armed"
    );
    ready(async || {
        let result = control.invoke("voipy_rec_fail_rx").await.unwrap();
        match result.trim() {
            "receive ENOSPC armed" => None,
            "receive ENOSPC injected" => Some(()),
            other => panic!("unexpected receive fault status: {other}"),
        }
    })
    .await;

    let frozen = files.each_ref().map(|file| fs::read(file).unwrap());
    for (partial, prefix) in frozen.iter().zip(&before) {
        assert!(partial.starts_with(prefix), "captured PCM was modified");
    }
    verify_segment(files, false);
    // Check that the write error, not the stop command, froze both tracks.
    sleep(Duration::from_millis(250)).await;
    assert_eq!(
        track_lengths(files),
        frozen.each_ref().map(|pcm| pcm.len() as u64)
    );
    assert_eq!(
        control.invoke("voipy_rec_stop").await.unwrap().trim(),
        "recording failed"
    );
    for (file, pcm) in files.iter().zip(frozen) {
        assert!(
            fs::read(file).unwrap() == pcm,
            "{} changed after the fault",
            file.display()
        );
        assert!(!file.with_extension("wav").exists());
    }
}

async fn stall_writer(caller: &BaresipControl) {
    assert_eq!(
        caller.invoke("voipy_rec_stall").await.unwrap().trim(),
        "writer stall armed"
    );
    ready(
        async || match caller.invoke("voipy_rec_stall").await.unwrap().trim() {
            "writer stall armed" => None,
            "writer stalled" => Some(()),
            other => panic!("unexpected writer status: {other}"),
        },
    )
    .await;
}

async fn verify_stalled_writer(
    caller: &BaresipControl,
    callee: &BaresipControl,
    files: &[std::path::PathBuf; 2],
    peer_files: &[std::path::PathBuf; 2],
) {
    for control in [caller, callee] {
        assert_eq!(
            control.invoke("voipy_rec_start").await.unwrap().trim(),
            "recording started"
        );
    }
    wait_for_samples(files).await;
    wait_for_samples(peer_files).await;
    let before = files.each_ref().map(|file| fs::read(file).unwrap());

    stall_writer(caller).await;
    let peer_rx = &peer_files[1];
    let offset = fs::metadata(peer_rx).unwrap().len();
    // The peer must receive new transmit PCM while the caller's writer is still stalled.
    ready(async || (fs::metadata(peer_rx).unwrap().len() >= offset + 4_000).then_some(())).await;
    assert_eq!(
        caller.invoke("voipy_rec_stall").await.unwrap().trim(),
        "writer stalled"
    );
    ready(
        async || match caller.invoke("voipy_rec_stall").await.unwrap().trim() {
            "writer stalled" => None,
            "recording queue full" => Some(()),
            other => panic!("unexpected writer status: {other}"),
        },
    )
    .await;

    let frozen = files.each_ref().map(|file| fs::read(file).unwrap());
    for (partial, prefix) in frozen.iter().zip(&before) {
        assert!(partial.starts_with(prefix), "captured PCM was modified");
    }
    verify_segment(files, false);
    // Media on both tracks continues after overflow, while the failed files stay frozen.
    let offsets = track_lengths(peer_files);
    wait_for_new_samples(peer_files, offsets).await;
    verify_tone(
        &fs::read(&peer_files[0]).unwrap()[offsets[0] as usize..],
        660.,
        440.,
    );
    verify_tone(
        &fs::read(peer_rx).unwrap()[offsets[1] as usize..],
        440.,
        660.,
    );
    assert_eq!(
        caller.invoke("voipy_rec_stop").await.unwrap().trim(),
        "recording failed: queue full"
    );
    assert_eq!(
        callee.invoke("voipy_rec_stop").await.unwrap().trim(),
        "recording stopped"
    );
    for (file, pcm) in files.iter().zip(frozen) {
        assert!(
            fs::read(file).unwrap() == pcm,
            "{} changed after overflow",
            file.display()
        );
        assert!(!file.with_extension("wav").exists());
    }
}

async fn connect(caller: &mut BaresipControl, callee: &mut BaresipControl, port: u16) {
    caller
        .invoke(&format!("dial sip:bob@127.0.0.1:{port}"))
        .await
        .unwrap();
    event(callee, Kind::Incoming).await;
    callee.invoke("accept").await.unwrap();
    for control in [caller, callee] {
        event(control, Kind::Lifecycle(CallEvent::Connected)).await;
    }
}

#[test]
#[ignore = "requires Arch/CachyOS baresip and libre headers, dbus-daemon, cc, pkg-config, and FFmpeg"]
fn manual_recording_stop_hangup_and_crash() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let ports = [
                UdpSocket::bind("127.0.0.1:0").unwrap(),
                UdpSocket::bind("127.0.0.1:0").unwrap(),
            ];
            let [alice_port, bob_port] = ports
                .each_ref()
                .map(|socket| socket.local_addr().unwrap().port());
            let mut alice = Peer::new("alice", alice_port, 440).await;
            let mut bob = Peer::new("bob", bob_port, 660).await;
            install_filter(&alice);
            install_filter(&bob);
            drop(ports);
            let mut caller = alice.start("alice").await;
            let mut callee = bob.start("bob").await;
            assert_eq!(
                caller.invoke("voipy_rec_start").await.unwrap().trim(),
                "not connected"
            );
            connect(&mut caller, &mut callee, bob_port).await;
            event(&mut caller, Kind::MediaEstablished).await;
            let first = segment(alice.config.path(), 1);
            assert!(first.iter().all(|path| !path.exists()));
            assert_eq!(
                caller.invoke("voipy_rec_start").await.unwrap().trim(),
                "recording started"
            );
            wait_for_samples(&first).await;
            verify_tone(&fs::read(&first[0]).unwrap(), 440., 660.);
            verify_mute(&caller, &first).await;
            verify_hold(&caller, &mut callee, &first).await;
            stall_writer(&caller).await;
            let before_drain = track_lengths(&first);
            sleep(Duration::from_millis(250)).await;
            assert_eq!(track_lengths(&first), before_drain);
            assert_eq!(
                caller.invoke("voipy_rec_stop").await.unwrap().trim(),
                "recording stopped"
            );
            assert!(
                track_lengths(&first)
                    .into_iter()
                    .zip(before_drain)
                    .all(|(after, before)| after > before),
                "clean stop did not drain queued audio on both tracks"
            );
            let lengths = first
                .each_ref()
                .map(|path| fs::metadata(path).unwrap().len());
            sleep(Duration::from_millis(250)).await;
            assert_eq!(
                first
                    .each_ref()
                    .map(|path| fs::metadata(path).unwrap().len()),
                lengths
            );
            verify_segment(&first, true);

            // Pre-create the receive path so opening it fails after transmit was opened.
            let failed = segment(alice.config.path(), 2);
            let marker = b"existing recording data";
            fs::write(&failed[1], marker).unwrap();
            assert_eq!(
                caller.invoke("voipy_rec_start").await.unwrap().trim(),
                "recording failed"
            );
            // Give the connected call time to deliver more audio before checking rollback.
            sleep(Duration::from_millis(250)).await;
            assert!(fs::read(&failed[0]).unwrap().is_empty());
            assert_eq!(fs::read(&failed[1]).unwrap(), marker);
            assert_eq!(
                caller.invoke("voipy_rec_stop").await.unwrap().trim(),
                "recording failed"
            );
            assert!(
                failed
                    .iter()
                    .all(|file| !file.with_extension("wav").exists())
            );

            let disk_full = segment(alice.config.path(), 3);
            verify_receive_disk_full(&caller, &disk_full).await;

            let stalled = segment(alice.config.path(), 4);
            verify_stalled_writer(&caller, &callee, &stalled, &segment(bob.config.path(), 1)).await;

            // Restart recording without redialing or restarting either peer.
            let second = segment(alice.config.path(), 5);
            assert_eq!(
                caller.invoke("voipy_rec_start").await.unwrap().trim(),
                "recording started"
            );
            wait_for_samples(&second).await;
            caller.invoke("hangup").await.unwrap();
            for control in [&mut caller, &mut callee] {
                event(control, Kind::Lifecycle(CallEvent::Ended)).await;
            }
            assert_eq!(
                caller.invoke("voipy_rec_stop").await.unwrap().trim(),
                "not recording"
            );
            verify_segment(&second, true);
            assert_eq!(
                first
                    .each_ref()
                    .map(|path| fs::metadata(path).unwrap().len()),
                lengths
            );

            connect(&mut caller, &mut callee, bob_port).await;
            let interrupted = segment(alice.config.path(), 6);
            assert_eq!(
                caller.invoke("voipy_rec_start").await.unwrap().trim(),
                "recording started"
            );
            wait_for_samples(&interrupted).await;
            timeout(DEADLINE, alice.crash()).await.unwrap();
            verify_segment(&interrupted, false);
            assert!(
                interrupted
                    .iter()
                    .all(|file| !file.with_extension("wav").exists())
            );
            // The surviving dialog has no peer to acknowledge teardown.
            timeout(DEADLINE, bob.crash()).await.unwrap();
        });
}
