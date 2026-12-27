#!/usr/bin/env bash
set -euo pipefail
dnf -y install gcc-c++ clang clang-devel pkgconf-pkg-config make rust cargo nodejs nodejs-npm \
  pipewire-devel pipewire pipewire-utils pipewire-module-filter-chain-lv2 lv2 lsp-plugins-lv2 \
  gtk3-devel webkit2gtk4.1-devel libayatana-appindicator-gtk3-devel librsvg2-devel openssl-devel \
  dbus-devel unzip file
npm install -g pnpm@10
recipe="$PWD/recipe/.github/fedora"
out="$PWD/out/linuxmeeter"
mkdir -p "$out"/{bin,libexec,lib64/ladspa,share/applications,share/licenses/noise-suppression-for-voice}
cp -a /usr/lib64/lv2 "$out/lib64/"
install -Dm755 /usr/lib64/spa-0.2/filter-graph/libspa-filter-graph-plugin-lv2.so \
  "$out/lib64/spa-0.2/filter-graph/libspa-filter-graph-plugin-lv2.so"
cp -a /usr/share/licenses/{lsp-plugins-lv2,lv2,pipewire} "$out/share/licenses/"
curl -fsSL --retry 3 https://github.com/werman/noise-suppression-for-voice/releases/download/v1.22/linux-rnnoise.zip -o rnnoise.zip
echo 'df97df45a4ce81709ec20db75d3f771e4fcad33c5b863d1c29a87e9a49f186aa  rnnoise.zip' | sha256sum -c -
curl -fsSL --retry 3 https://raw.githubusercontent.com/werman/noise-suppression-for-voice/v1.22/LICENSE -o rnnoise-license
echo '8ceb4b9ee5adedde47b31e975c1d90c73ad27b6b165a1dcd80c7c545eb65b903  rnnoise-license' | sha256sum -c -
cp rnnoise-license "$out/share/licenses/noise-suppression-for-voice/LICENSE"
export LINUXMEETER_RNNOISE_DIR="$out/lib64/ladspa" LM_TEST_RNNOISE=1 LM_BUILD_SHA="$SOURCE"
unzip -p rnnoise.zip linux-rnnoise/ladspa/librnnoise_ladspa.so > "$LINUXMEETER_RNNOISE_DIR/librnnoise_ladspa.so"
cd source
python3 "$recipe/portable.py"
pnpm install --frozen-lockfile --ignore-scripts
pnpm test
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=3
cargo test --locked -p lm-protocol -p lm-engine
make test-audio
pnpm exec tauri build --ci --no-bundle -- --locked
install -m755 target/release/linuxmeeter "$out/libexec/linuxmeeter"
install -m755 "$recipe/launcher" "$out/bin/linuxmeeter"
cp LICENSE "$out"
cp packaging/linuxmeeter.desktop "$out/share/applications/"
for size in 32 128 512; do
  icon="${size}x${size}.png"
  if [[ $size == 512 ]]; then icon=icon.png; fi
  install -Dm644 "src-tauri/icons/$icon" "$out/share/icons/hicolor/${size}x${size}/apps/linuxmeeter.png"
done
"$out/bin/linuxmeeter" ctl help > help.txt 2>&1
grep -F 'usage: linuxmeeter ctl' help.txt
