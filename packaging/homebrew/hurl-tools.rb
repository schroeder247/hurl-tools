# Homebrew formula for hurl-tools
# To install: brew install schroeder247/tap/hurl-tools

class HurlTools < Formula
  desc "Language server, debug adapter, and runner for Hurl HTTP testing files"
  homepage "https://github.com/schroeder247/hurl-tools"
  version "0.1.0"
  license "Apache-2.0"

  # NOTE: Update SHA256 checksums from release .sha256 files before publishing
  on_macos do
    on_intel do
      url "https://github.com/schroeder247/hurl-tools/releases/download/v#{version}/hurl-tools-#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_SHA256"
    end
    on_arm do
      url "https://github.com/schroeder247/hurl-tools/releases/download/v#{version}/hurl-tools-#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_SHA256"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/schroeder247/hurl-tools/releases/download/v#{version}/hurl-tools-#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_SHA256"
    end
    on_arm do
      url "https://github.com/schroeder247/hurl-tools/releases/download/v#{version}/hurl-tools-#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_SHA256"
    end
  end

  def install
    bin.install "hurl-lsp"
    bin.install "hurl-dap"
    bin.install "hurl-runner"
  end

  test do
    assert_match "hurl-lsp", shell_output("#{bin}/hurl-lsp --version 2>&1", 1)
  end
end
