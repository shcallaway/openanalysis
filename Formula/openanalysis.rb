class Openanalysis < Formula
  desc "Validator and converters for OpenAnalysis, an open format for DJ prep data"
  homepage "https://github.com/shcallaway/openanalysis"
  version "1.1.0"
  license "Apache-2.0"

  base = "https://github.com/shcallaway/openanalysis/releases/download/v#{version}/openanalysis-v#{version}"

  on_macos do
    on_arm do
      url "#{base}-aarch64-apple-darwin.tar.gz"
      sha256 "0000000000000000000000000000000000000000000000000000000000000000"
    end
    on_intel do
      url "#{base}-x86_64-apple-darwin.tar.gz"
      sha256 "0000000000000000000000000000000000000000000000000000000000000000"
    end
  end

  on_linux do
    on_arm do
      url "#{base}-aarch64-unknown-linux-musl.tar.gz"
      sha256 "0000000000000000000000000000000000000000000000000000000000000000"
    end
    on_intel do
      url "#{base}-x86_64-unknown-linux-musl.tar.gz"
      sha256 "0000000000000000000000000000000000000000000000000000000000000000"
    end
  end

  def install
    bin.install "openanalysis"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/openanalysis --version")
  end
end
