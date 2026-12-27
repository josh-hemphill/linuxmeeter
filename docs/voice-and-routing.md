# Voice, routing and recording

This branch builds on LinuxMeeter 0.6.15. It shares the stable version's config directory, device names and control socket. Keep a backup made by your current build before trying it. Never run two mixers that own the same virtual devices. For development, use the private tests below.

## Voice

Select a source on a hardware strip and open **DYN**. Set the speech threshold and hold, then enable **VOICE**. The source stays stereo even when one channel is duplicated. The threshold is a speech probability from 0 to 99 percent. The separate LSP gate responds to signal level in dB.

The optional provider is the stereo LADSPA plug-in from [Werman noise-suppression-for-voice v1.22](https://github.com/werman/noise-suppression-for-voice/releases/tag/v1.22). The RNNoise library by itself does not include this plug-in. No model or plug-in is downloaded or bundled. An in-process plug-in runs with the user's permissions. Use a trusted build. Profiles cannot choose a library, plug-in label, command or graph.

The engine checks for `librnnoise_ladspa.so` in the LADSPA directories under `/usr/lib64`, `/usr/lib`, Debian x86-64 and arm64 multiarch directories, and `/app/lib`. An absolute `LINUXMEETER_RNNOISE_DIR` overrides that search for portable builds. The override must name the directory itself. Avoid writable shared directories. Arch's optional package is `noise-suppression-for-voice`. On Fedora and atomic desktops, check that the library and the PipeWire LADSPA and LV2 modules are visible inside the application's runtime.

Voice defaults to off with 60% threshold and 250 ms hold. The range is 200 to 1,000 ms. Profiles retain millisecond precision. Processing rounds up to a 10 ms frame. For example, a request for 253 ms takes effect as 260 ms. Hold keeps the voice gate open after speech. The plug-in adds about 30 ms at 48 kHz, apart from device, scheduling and resampling delays. Lookahead and dry blend are zero. The rate request applies to the filter alone. This build does not independently verify the negotiated plug-in rate or validate the plug-in binary's version.

The path is the selected pair → optional suppression → gate → compressor → EQ → stereo controls → bus sends. The pre-meter sees the source. The matrix sends only the strip output. Changing threshold or hold updates controls. Switching the effect on or off rebuilds that mic. On missing provider or module load failure the mic stays disconnected. Open **BLOCKED** and retry after correcting the problem. Unreadable saved voice settings block that mic across restarts. Edit the threshold or hold to repair them. If a damaged profile forces startup into a fallback mixer, check the hardware mutes before unmuting. Turning voice off explicitly allows the dry mic again. A third-party plug-in crash can still take down the mixer.

**Reconnect** in a hardware header reloads just that mic or A output. **Settings → External microphone filters** shows additional source choices for this session. A selected filter stays in its profile. Avoid feedback and double processing.

## Applications and local inspection

**APPS** groups playback streams by application name, falling back to the node name. The menu remembers one preferred virtual strip per name and profile. Names are not unique identities. A selection applies to every matching stream. Linked destinations are shown separately. **Forget** removes the rule and asks the session manager to release the current target. A release for a closed app is pending only for this mixer session. The profile and export include saved rules. The phone remote omits the Apps list.

The session manager controls actual stream moves. Rules are reapplied for new streams, new sinks, profile changes and reconnects. A manual move can last until the stream reopens. An assignment cannot prevent the session manager briefly playing a stream elsewhere on startup. For sensitive sources keep the default strip off outgoing microphone buses. Avoid running a second helper that assigns the same apps.

`linuxmeeter ctl status --json` reads a version 1 local snapshot with the profile, strip IDs, selected pairs and routes, voice preferences and errors, buses, and apps. Treat this as private. A bus node being online does not prove sound reaches a speaker.

## Mixing and profiles

**DYN** also provides post-EQ mono, swap and balance. Mono averages both channels. Balance attenuates one side. Each A or B bus has an independent EQ before the limiter. Copy destinations are grouped by bus kind. The EQ offers notch, four-octave band-pass and one to four cut stages. Open **EQ preset** to copy or paste the versioned JSON for one EQ. Preview the switch, bands and color count before applying. The editor rejects oversized lists and unsupported values.

Older profiles default to identity stereo, disabled suppression and empty app rules. Older releases may reject a profile containing unfamiliar filter kinds or silently ignore new settings including voice. Use separate profile backups for rollback. New settings retain the existing behavior for global virtual gains and hardware output selection.

## Recording

**REC** opens the local bus selector. Choose one bus and a new WAV path. The recording takes the final stereo signal after the bus limiter. The output is 48 kHz signed 16-bit PCM. The worker creates a private file with exclusive creation and never overwrites an existing path. A full buffer, a format change, an I/O failure, a five-second gap in frames or the RIFF size limit ends the capture. There is no default-device fallback.

Use **STOP** to finish. Hiding or minimizing the window, switching profiles, losing the server or removing the bus ends recording. On Wayland the compositor can also stop drawing the mixer when you change workspaces or cover the window. Two consecutive missed one-second frame checks stop capture and the mixer reports why. Captures never resume automatically. Normal exit waits for the file to finish syncing, which can delay exit on slow storage. A failed recording can leave a partial file. A crash or forced exit may leave an incomplete header.

## Verification and prior art

Run `cargo test --locked --workspace`, `pnpm check`, `pnpm test` and `pnpm build`. With the PipeWire modules and LSP plug-ins available, use `make test-audio` for a throwaway daemon. Never run ignored audio tests directly against a desktop.

For the optional provider test, set `LM_TEST_RNNOISE=1` and optionally `LINUXMEETER_RNNOISE_DIR` before the private run. Repeat the microphone switch test with the flag unset and the directory pointing to a nonexistent directory. The harness has no real hardware or WirePlumber. It checks the metadata requests, audio and topology. Desktop routing, hotplug, plug-in latency and device-specific negotiation still need on-device checks.

The Apps work adapts [malnon-labs' panel and matcher](https://github.com/malnon-labs/linuxmeeter/commit/6bb61d9) and [recovery changes](https://github.com/malnon-labs/linuxmeeter/commit/2cd42a2). Other references include [Potato's LADSPA wiring](https://github.com/imshodj/linuxmeeter-potato/commit/4694732), [gwebb417's stereo matrix](https://github.com/gwebb417/linuxmeeter/commit/05534f4), [ThunderMeter's EQ measurements](https://github.com/MadeByJay/thundermeter/commit/e81d0ce) and [li-chx's bus recording](https://github.com/li-chx/linuxmeeter/commit/50e254f). This branch uses the project's GPL-3.0-or-later license. No TuxMeeter code, models or recordings are included.
