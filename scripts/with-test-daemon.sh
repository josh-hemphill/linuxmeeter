#!/usr/bin/env bash
# Run a command against a private, throwaway PipeWire daemon.
#
# The default daemon has no hardware or session manager, only a null sink
# standing in for a sound card. It listens on its own socket inside a temp
# runtime dir, so nothing here can see — or disturb — the user's real audio
# session. XDG_CONFIG_HOME is redirected too, so tests never touch
# ~/.config/linuxmeeter.
#
#   make test-audio
#   make test-policy  # WirePlumber policy without device monitors
set -euo pipefail

if ! command -v pipewire >/dev/null 2>&1; then
    echo "with-test-daemon: 'pipewire' is not installed; cannot run audio tests" >&2
    exit 127
fi

# The optional policy test uses the real WirePlumber policy with hardware
# monitors disabled, temporary state and a separate D-Bus session.
policy=false
if [[ ${1:-} == --policy ]]; then
    shift
    for tool in wireplumber dbus-run-session pw-metadata pw-cat; do
        command -v "$tool" >/dev/null || { echo "$tool is required" >&2; exit 127; }
    done
    # Isolate the whole test session. The cleanup trap can then stop and
    # reap our own policy process directly.
    exec dbus-run-session -- "$0" --private-policy "$@"
elif [[ ${1:-} == --private-policy ]]; then
    shift
    policy=true
fi

quantum=${LM_TEST_QUANTUM:-1024}
case "$quantum" in
    128|256|512|1024) ;;
    *) echo "LM_TEST_QUANTUM must be 128, 256, 512 or 1024" >&2; exit 2 ;;
esac

DIR=$(mktemp -d "${TMPDIR:-/tmp}/linuxmeeter-test.XXXXXX")
DAEMON_PID=""
POLICY_PID=""

cleanup() {
    if [[ -n $POLICY_PID ]]; then
        kill "$POLICY_PID" 2>/dev/null || true
        wait "$POLICY_PID" 2>/dev/null || true
    fi
    if [ -n "$DAEMON_PID" ] && kill -0 "$DAEMON_PID" 2>/dev/null; then
        kill "$DAEMON_PID" 2>/dev/null || true
        wait "$DAEMON_PID" 2>/dev/null || true
    fi
    rm -rf "$DIR"
}
trap cleanup EXIT INT TERM

mkdir -p "$DIR/run" "$DIR/config/pipewire/pipewire.conf.d"
chmod 700 "$DIR/run"

# Drop-in over the distro's stock pipewire.conf: fixed clock (so metering maths
# are predictable) plus one null sink named alsa_output.* — the engine only
# treats alsa_/bluez_ nodes as real devices.
cat > "$DIR/config/pipewire/pipewire.conf.d/10-linuxmeeter-test.conf" <<EOF
context.properties = {
    default.clock.rate        = 48000
    default.clock.quantum     = $quantum
    default.clock.min-quantum = $quantum
    default.clock.max-quantum = $quantum
}
context.objects = [
    { factory = adapter
      args = {
        factory.name     = support.null-audio-sink
        node.name        = "alsa_output.lm-test-sink"
        node.description = "linuxmeeter test sink"
        media.class      = Audio/Sink
        audio.position   = [ FL FR ]
        object.linger    = true
        # No session manager here, so the adapter must configure its own ports.
        adapter.auto-port-config = {
            mode     = dsp
            monitor  = false
            control  = false
            position = preserve
        }
      }
    }
EOF
if ! "$policy"; then
    cat >> "$DIR/config/pipewire/pipewire.conf.d/10-linuxmeeter-test.conf" <<'EOF'
    # The session manager's "default" metadata, naming the default output.
    { factory = metadata
      args = {
        metadata.name = default
        metadata.values = [
          { key = default.audio.sink value = "{\"name\":\"alsa_output.lm-test-sink\"}" }
        ]
      }
    }
EOF

    # Client-side counterpart: every stream this process creates (the filter-chain
    # modules' capture/playback streams, meter taps, the test tone) also needs to
    # configure its own ports, for the same reason.
    for conf in client.conf.d client-rt.conf.d; do
        mkdir -p "$DIR/config/pipewire/$conf"
        cat > "$DIR/config/pipewire/$conf/10-linuxmeeter-test.conf" <<'EOF'
stream.properties = {
    adapter.auto-port-config = { mode = dsp, monitor = false, control = false, position = preserve }
}
filter.properties = {
    adapter.auto-port-config = { mode = dsp, monitor = false, control = false, position = preserve }
}
EOF
    done
fi
echo ']' >> "$DIR/config/pipewire/pipewire.conf.d/10-linuxmeeter-test.conf"

export PIPEWIRE_RUNTIME_DIR="$DIR/run"
XDG_RUNTIME_DIR="$DIR/run" XDG_CONFIG_HOME="$DIR/config" PIPEWIRE_CORE=lm-test \
    pipewire </dev/null >"$DIR/daemon.log" 2>&1 &
DAEMON_PID=$!

# Wait for the socket rather than sleeping a fixed amount.
for _ in $(seq 100); do
    [ -S "$DIR/run/lm-test" ] && break
    sleep 0.05
done
if [ ! -S "$DIR/run/lm-test" ]; then
    echo "with-test-daemon: daemon failed to start" >&2
    cat "$DIR/daemon.log" >&2
    exit 1
fi

export XDG_RUNTIME_DIR="$DIR/run"
export XDG_CONFIG_HOME="$DIR/config"
export PIPEWIRE_REMOTE=lm-test
export LM_TEST_DAEMON=1

if "$policy"; then
    export LM_TEST_POLICY=1
    mkdir -p "$DIR/state" "$DIR/cache" "$DIR/home"
    # Keep Cargo's normal environment. Only the policy process needs a
    # separate home and state directory.
    HOME="$DIR/home" XDG_STATE_HOME="$DIR/state" XDG_CACHE_HOME="$DIR/cache" \
        DBUS_SYSTEM_BUS_ADDRESS="unix:path=$DIR/no-system-bus" \
        wireplumber --profile=policy >"$DIR/policy.log" 2>&1 &
    POLICY_PID=$!
    ready=false
    for _ in $(seq 100); do
        if pw-metadata -n default 0 default.audio.sink 2>/dev/null | grep -q 'alsa_output.lm-test-sink'; then
            ready=true
            break
        fi
        kill -0 "$POLICY_PID" 2>/dev/null || break
        sleep 0.05
    done
    if ! "$ready"; then
        cat "$DIR/policy.log" >&2
        exit 1
    fi
fi

set +e
"$@"
status=$?
set -e

# Surface daemon complaints when the command failed — they usually explain why.
if [ $status -ne 0 ] && [ -s "$DIR/daemon.log" ]; then
    echo "--- test daemon log ---" >&2
    tail -30 "$DIR/daemon.log" >&2
fi
if [[ $status -ne 0 && -s "$DIR/policy.log" ]]; then
    tail -30 "$DIR/policy.log" >&2
fi
exit $status
