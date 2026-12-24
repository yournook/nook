# The template of the formula for Homebrew. `scripts/release.sh assemble` fills in what is
# between two @, and each release has the result as its file nook.rb.
class Nook < Formula
  desc "Quality control for AI coding agents"
  homepage "https://github.com/yournook/nook"
  version "@VERSION@"
  license "Apache-2.0"

  on_macos do
    on_arm do
      url "https://github.com/yournook/nook/releases/download/v@VERSION@/nook-aarch64-apple-darwin.tar.gz"
      sha256 "@aarch64-apple-darwin@"
    end
    on_intel do
      url "https://github.com/yournook/nook/releases/download/v@VERSION@/nook-x86_64-apple-darwin.tar.gz"
      sha256 "@x86_64-apple-darwin@"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/yournook/nook/releases/download/v@VERSION@/nook-aarch64-unknown-linux-musl.tar.gz"
      sha256 "@aarch64-unknown-linux-musl@"
    end
    on_intel do
      url "https://github.com/yournook/nook/releases/download/v@VERSION@/nook-x86_64-unknown-linux-musl.tar.gz"
      sha256 "@x86_64-unknown-linux-musl@"
    end
  end

  def install
    bin.install "nook"
    prefix.install "THIRD-PARTY-LICENSES.txt"
  end

  test do
    assert_equal "nook #{version}", shell_output("#{bin}/nook --version").strip
  end
end
