# Voice, routing and recording

This branch builds on LinuxMeeter 0.6.15. It shares the stable version's config directory, device names and control socket. Keep a backup made by your current build before trying it. Never run two mixers that own the same virtual devices. For development, use the private tests below.

## Voice

Select a source on a hardware strip and open **DYN**. Set the speech threshold and hold, then enable **VOICE**. The source stays stereo even when one channel is duplicated. The threshold is a speech probability from 0 to 99 percent. The separate LSP gate responds to signal level in dB.

The optional provider is the stereo LADSPA plug-in from [Werman noise-suppression-for-voice v1.22](https://github.com/werman/noise-suppression-for-voice/releases/tag/v1.22). The RNNoise library by itself does not include this plug-in. No model or plug-in is downloaded or bundled. An in-process plug-in runs with the user's permissions. Use a trusted build. Profiles cannot choose a library, plug-in label, command or graph.

The engine checks for `librnnoise_ladspa.so` in the LADSPA directories under `/usr/lib64`, `/usr/lib`, Debian x86-64 and arm64 multiarch directories, and `/app/lib`. An absolute `LINUXMEETER_RNNOISE_DIR` overrides that search for portable builds. The override must name the directory itself. Avoid writable shared directories. Arch's optional package is `noise-suppression-for-voice`. On Fedora and atomic desktops, check that the library and the PipeWire LADSPA and LV2 modules are visible inside the application's runtime.

Voice defaults to off with 60% threshold and 250 ms hold. The range is 200 to 1,000 ms. Profiles retain millisecond precision. Processing rounds up to a 10 ms frame. For example, a request for 253 ms takes effect as 260 ms. Hold keeps the voice gate open after speech. The plug-in adds about 30 ms at 48 kHz, apart from device, scheduling and resampling delays. Lookahead and dry blend are zero. The rate request applies to the filter alone. This build does not independently verify the negotiated plug-in rate or validate the plug-in binary's version.

The path is the selected pair → optional suppression → gate → compressor → optional de-esser → EQ → stereo controls → bus sends. The pre-meter sees the source. The matrix sends only the strip output. Changing threshold or hold updates controls. Switching the effect on or off rebuilds that mic. On missing provider or module load failure the mic stays disconnected. Open **BLOCKED** and retry after correcting the problem. Unreadable saved voice settings block that mic across restarts. Edit the threshold or hold to repair them. If a damaged profile forces startup into a fallback mixer, check the hardware mutes before unmuting. Turning voice off explicitly allows the dry mic again. A third-party plug-in crash can still take down the mixer.

**Reconnect** in a hardware header reloads just that mic or A output. **Settings → External microphone filters** shows additional source choices for this session. A selected filter stays in its profile. Avoid feedback and double processing.

## Applications and local inspection

**APPS** groups playback streams by application name, falling back to the node name. The menu remembers one preferred virtual strip per name and profile. Names are not unique identities. A selection applies to every matching stream. Linked destinations are shown separately. **Forget** removes the rule and asks the session manager to release the current target. A release for a closed app is pending only for this mixer session. The profile and export include saved rules. The phone remote omits the Apps list.

The session manager controls actual stream moves. Rules are reapplied for new streams, new sinks, profile changes and reconnects. A manual move can last until the stream reopens. An assignment cannot prevent the session manager briefly playing a stream elsewhere on startup. For sensitive sources keep the default strip off outgoing microphone buses. Avoid running a second helper that assigns the same apps.

`linuxmeeter ctl status --json` reads a version 1 local snapshot with the profile, strip IDs, selected pairs and routes, voice preferences and errors, buses, observed node-to-node links, talk state and apps. The local socket also accepts absolute commands such as `linuxmeeter ctl gain A1 -6`, `linuxmeeter ctl route strip:1 B1 on` and `linuxmeeter ctl solo strip:3 off`. Confirmation covers the requested mixer state. The session manager can still change physical links. Treat this information as private. A bus node being online does not prove sound reaches a speaker.

## Mixing and profiles

**DYN** also provides post-EQ mono, swap and balance. Mono averages both channels. Balance attenuates one side. Each A or B bus has an independent EQ before the limiter. Copy destinations are grouped by bus kind. The EQ offers notch, four-octave band-pass and one to four cut stages. Open **EQ preset** to copy or paste the versioned JSON for one EQ. Preview the switch, bands and color count before applying. The editor rejects oversized lists and unsupported values.

Older profiles default to identity stereo, disabled suppression and empty app rules. Older releases may reject a profile containing unfamiliar filter kinds or silently ignore new settings including voice. Use separate profile backups for rollback. New settings retain the existing behavior for global virtual gains and hardware output selection.

**EQ preset** also reads a limited set of Equalizer APO or AutoEQ parametric lines with frequency and Q (PK, LS, LSC, HS, HSC, LP, HP and NO), and a single enabled, linked EasyEffects EQ with x1 slopes. Imports use up to 12 active bands. The preview shows the external preamp but leaves gain and the four color bands alone. Allow headroom before applying. Filter shapes may differ between engines. Paths, scripts and other processors are never run.

The mixer remembers normal window size. Use Alt + wheel to change a fader or knob, adding Shift for fine steps. Ordinary scrolling moves the rack. Up to five A buses and three B buses are available. A hardware output can stay unassigned. Its internal mix remains available for recording. Assign a real device before listening.

## Studio

Open **Studio** from the top bar. Closing this panel releases talk. Active sessions remain visible in the top bar, where **Stop** ends playback, monitoring, returns and network audio together. Use the separate recording stop to finish a WAV. Hiding the mixer, replacing the graph or changing profiles also ends sessions. Reopen Studio for individual stop buttons or a connection error.

- **Mix** sends one final B bus through an assigned A output at −12 dB. Use headphones. Remove duplicate direct sends first. Check for external feedback paths before listening. After a session sends audio to an A bus, that bus waits for the chosen output if it disconnects. It will not automatically switch to another port on the same card. Choose a different device explicitly to redirect it.
- **Mix → Push to talk** arms hardware inputs in this profile. Unmute the intended strips and hold the button or focus it and hold Space. Release, loss of focus or a missed 400 ms renewal closes capture. Explicit mute wins and disarming also mutes. Talk controls capture, so previously transmitted audio can still arrive through downstream buffers or delays. This is an in-window control.
- **Pads** saves up to eight named snapshots of input routes, levels, mute and solo per profile. Preview before recall. Current mic mutes are preserved. Removing a channel retires pads that reference it. You can still inspect or delete them. Retired pads count toward the eight-pad limit. Pads contain no programs or file paths.
- **Profiles** can rename a saved profile to an unused name on filesystems supporting hard links. **Load as written** immediately applies saved devices, levels, app rules and routing to the live mixer. It suppresses profile autosave and output fallback while active. It can open microphones. Normal safety validation and transient solo reset still apply. Exit preview to reload the selected profile or use Save as new profile for an editable copy.
- **Effects** adds a full-band de-esser with a 5.2 kHz high-pass detector. Setting 0–500 ms of delay on a bus rebuilds it and can end a recording. Muting a delayed bus also clears its tail, stops Studio sessions and ends any recording using that bus, including when mute comes from a phone. Check synchronization by ear or with a loopback measurement.
- **Echo** and **Room** share post-fader sends, each with one return level divided among the selected inputs. A return can feed only buses already receiving all its inputs. Talk-gated inputs are excluded. Changing routes, solo or mute closes returns and monitoring. Echo has three taps at 160, 320 and 480 ms. Room uses a generated stereo impulse with the PipeWire convolver. It needs Linux anonymous files and access to the process's own file descriptors through procfs.
- **Playback** accepts a local uncompressed stereo PCM16 WAV at 48 kHz up to 64 MiB. Choose destinations explicitly. Audio enters each bus before its processing. Sending to B makes playback audible to apps using that virtual microphone.

Profile TOML keeps optional settings in `[studio]`. `talk` and `deess` are strip ID arrays, `delays` maps bus IDs to milliseconds, and `pads` holds named layouts and input snapshots. Sessions, network addresses, recording paths and held buttons are never restored from these fields. Older builds may ignore talk gates, assign an unassigned output or reject A5. Restore a backup made by the older build before downgrading.

### Network audio

VBAN is off until you select **Send** or **Listen**. Choose a private IPv4 or loopback host, UDP port from 1024 to 65535 and stream name of 1–16 ASCII letters, digits, underscores or hyphens. Use only on a trusted network. Audio is unencrypted and unauthenticated. Sender IP and stream name filters cannot establish identity. No firewall or discovery settings are changed.

Send selects one final bus and requires the optional host PipeWire module `libpipewire-module-vban-send`. The built-in receiver binds one specific local address and accepts one configured sender and stream in stereo PCM16 at 48 kHz. Listening starts unrouted. Select a bus and explicitly set the network route. Stop before changing direction. Packet loss, clock drift, control-loop stalls and the bounded 4096-frame receive queue can cause audible gaps. Test with loopback first.

## Recording

**REC** opens the local bus selector. Choose one or more buses, a trim and a new WAV path. The recording takes the final stereo signal after each bus limiter and any delay. Selecting multiple buses makes one stereo file. Each bus contributes 1/N of its signal before trim. Shared material can cause phasing, especially with unequal delays. The output is 48 kHz signed 16-bit PCM. The worker creates a private file with exclusive creation and never overwrites an existing path. A full buffer, a format change, an I/O failure, a five-second gap in frames or the RIFF size limit ends the capture. There is no default-device fallback.

Use **STOP** to finish. Hiding or minimizing the window, switching profiles, losing the server or removing the bus ends recording. On Wayland the compositor can also stop drawing the mixer when you change workspaces or cover the window. Two consecutive missed one-second frame checks stop capture and the mixer reports why. Captures never resume automatically. Normal exit waits for the file to finish syncing, which can delay exit on slow storage. A control-loop stall can interrupt playback or drop input before it reaches the recording queue. A saved file confirms the frames received were written, and does not guarantee uninterrupted capture. A failed recording can leave a partial file. A crash or forced exit may leave an incomplete header.

## Verification and prior art

Run `cargo test --locked --workspace`, `pnpm check`, `pnpm test` and `pnpm build`. With the PipeWire modules and LSP plug-ins available, use `make test-audio` for a throwaway daemon. Never run ignored audio tests directly against a desktop.

For the optional provider test, set `LM_TEST_RNNOISE=1` and optionally `LINUXMEETER_RNNOISE_DIR` before the private run. Repeat the microphone switch test with the flag unset and the directory pointing to a nonexistent directory. For a deliberately invalid library in the override directory, set `LM_TEST_BROKEN_RNNOISE=1` with `LM_TEST_RNNOISE` unset and run the same switch tests. For VBAN loopback also set `LM_TEST_VBAN=1` with the sender module present. The harness has no real hardware or WirePlumber. It checks the metadata requests, audio and topology. Desktop routing, hotplug, plug-in latency and device-specific negotiation still need on-device checks.

The Apps work adapts [malnon-labs' panel and matcher](https://github.com/malnon-labs/linuxmeeter/commit/6bb61d9) and [recovery changes](https://github.com/malnon-labs/linuxmeeter/commit/2cd42a2). Other references include [Potato's LADSPA wiring](https://github.com/imshodj/linuxmeeter-potato/commit/4694732), [gwebb417's stereo matrix](https://github.com/gwebb417/linuxmeeter/commit/05534f4), [ThunderMeter's EQ measurements](https://github.com/MadeByJay/thundermeter/commit/e81d0ce) and [li-chx's bus recording](https://github.com/li-chx/linuxmeeter/commit/50e254f). This branch uses the project's GPL-3.0-or-later license. No TuxMeeter code, models or recordings are included.
