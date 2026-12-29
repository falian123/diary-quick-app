#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

# 必须在 macOS 上原生构建：链接 AppKit 等系统框架，无法在 Windows 交叉编译。
if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "只能在 macOS 上构建（当前系统：$(uname -s)）。" >&2
  exit 1
fi
if ! command -v cargo >/dev/null 2>&1; then
  echo "未找到 cargo。请先安装 Rust（https://rustup.rs）并装好 Xcode Command Line Tools（xcode-select --install）。" >&2
  exit 1
fi

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
if [[ -z "$VERSION" ]]; then
  echo "无法从 Cargo.toml 读取版本号。" >&2
  exit 1
fi

APP="dist/mac/diary-quick.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

if [[ "${1:-}" == "--universal" ]]; then
  # 通用版：分别编译 Apple Silicon 与 Intel，再用 lipo 合并。
  rustup target add aarch64-apple-darwin x86_64-apple-darwin
  cargo build --release --locked --target aarch64-apple-darwin
  cargo build --release --locked --target x86_64-apple-darwin
  lipo -create \
    target/aarch64-apple-darwin/release/diary-quick \
    target/x86_64-apple-darwin/release/diary-quick \
    -output "$APP/Contents/MacOS/diary-quick"
else
  # 按本机架构原生构建（Apple Silicon 出 arm64，Intel 出 x86_64）。
  cargo build --release --locked
  cp target/release/diary-quick "$APP/Contents/MacOS/"
fi

cp assets/icon.icns "$APP/Contents/Resources/AppIcon.icns"
cat > "$APP/Contents/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>速记日记</string>
  <key>CFBundleDisplayName</key><string>速记日记</string>
  <key>CFBundleExecutable</key><string>diary-quick</string>
  <key>CFBundleIdentifier</key><string>io.github.falian123.diary-quick</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleShortVersionString</key><string>__VERSION__</string>
  <key>CFBundleVersion</key><string>__VERSION__</string>
  <key>LSUIElement</key><true/>
</dict>
</plist>
EOF
sed -i '' "s/__VERSION__/${VERSION}/g" "$APP/Contents/Info.plist"

# 本机 ad-hoc 签名，避免 Apple Silicon 上被系统拒绝运行。
codesign --force --sign - "$APP"

echo "Mac 版已生成：$APP"
echo "配置：$HOME/Library/Application Support/diary-quick/diary-config.json（也可设环境变量 DIARY_DIR）"
