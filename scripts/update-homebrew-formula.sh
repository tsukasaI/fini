#!/usr/bin/env bash
set -euo pipefail

if [ $# -ne 2 ]; then
  echo "usage: $0 <version> <assets-dir>" >&2
  exit 2
fi

VERSION="$1"
ASSETS_DIR="$2"
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
FORMULA="$REPO_ROOT/HomebrewFormula/fini.rb"

# VERSION is embedded verbatim in the Ruby heredoc below, so restrict it to a safe charset; guards
# manual invocation even though the release workflow also validates the tag.
if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]]; then
  echo "error: invalid version '$VERSION' (expected X.Y.Z or X.Y.Z-prerelease)" >&2
  exit 2
fi

if command -v sha256sum >/dev/null 2>&1; then
  SHA256() { sha256sum "$@"; }
else
  SHA256() { shasum -a 256 "$@"; }
fi

# Every tarball hashed below must be listed: `-c` only checks the lines that
# are there, so a checksums.txt missing one would leave that tarball unverified.
TARGET_MAC_INTEL=x86_64-apple-darwin
TARGET_MAC_ARM=aarch64-apple-darwin
TARGET_LINUX_INTEL=x86_64-unknown-linux-gnu
TARGET_LINUX_ARM=aarch64-unknown-linux-gnu
TARGETS=("$TARGET_MAC_INTEL" "$TARGET_MAC_ARM" "$TARGET_LINUX_INTEL" "$TARGET_LINUX_ARM")

for target in "${TARGETS[@]}"; do
  if ! grep -q "  fini-$target\.tar\.gz\$" "$ASSETS_DIR/checksums.txt"; then
    echo "error: checksums.txt has no entry for fini-$target.tar.gz" >&2
    exit 1
  fi
done

(cd "$ASSETS_DIR" && SHA256 -c checksums.txt >&2)

sha_for() {
  SHA256 "$ASSETS_DIR/fini-$1.tar.gz" | awk '{print $1}'
}

SHA_MAC_INTEL="$(sha_for "$TARGET_MAC_INTEL")"
SHA_MAC_ARM="$(sha_for "$TARGET_MAC_ARM")"
SHA_LINUX_INTEL="$(sha_for "$TARGET_LINUX_INTEL")"
SHA_LINUX_ARM="$(sha_for "$TARGET_LINUX_ARM")"

cat > "$FORMULA" <<EOF
class Fini < Formula
  desc "A lightweight file normalization CLI tool for AI coding agents"
  homepage "https://github.com/tsukasaI/fini"
  version "$VERSION"
  license "MIT"

  on_macos do
    on_intel do
      url "https://github.com/tsukasaI/fini/releases/download/v#{version}/fini-x86_64-apple-darwin.tar.gz"
      sha256 "$SHA_MAC_INTEL"
    end
    on_arm do
      url "https://github.com/tsukasaI/fini/releases/download/v#{version}/fini-aarch64-apple-darwin.tar.gz"
      sha256 "$SHA_MAC_ARM"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/tsukasaI/fini/releases/download/v#{version}/fini-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "$SHA_LINUX_INTEL"
    end
    on_arm do
      url "https://github.com/tsukasaI/fini/releases/download/v#{version}/fini-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "$SHA_LINUX_ARM"
    end
  end

  def install
    bin.install "fini"
  end

  test do
    system "#{bin}/fini", "--version"
  end
end
EOF

echo "Regenerated $FORMULA for v$VERSION" >&2
