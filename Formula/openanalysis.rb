class Openanalysis < Formula
  desc "Validator and converters for OpenAnalysis, an open format for DJ prep data"
  homepage "https://github.com/shcallaway/openanalysis"
  version "1.2.0"
  license "Apache-2.0"

  base = "https://github.com/shcallaway/openanalysis/releases/download/v#{version}/openanalysis-v#{version}"

  on_macos do
    on_arm do
      url "#{base}-aarch64-apple-darwin.tar.gz"
      sha256 "93703ece08aa97aaeb63ce3837c839a94a785267427605d9eb1a94f9fd26723a"
    end
    on_intel do
      url "#{base}-x86_64-apple-darwin.tar.gz"
      sha256 "7ac5c736d6cd20b1e8184c488f84c2e4266064e94e85a6d265a93b7e8dfff9e0"
    end
  end

  on_linux do
    on_arm do
      url "#{base}-aarch64-unknown-linux-musl.tar.gz"
      sha256 "b92d03838bd0d8db978732c370ff33bf86c6c9e9376c3f6e8f5924e76630de51"
    end
    on_intel do
      url "#{base}-x86_64-unknown-linux-musl.tar.gz"
      sha256 "ac4c7605c0946bc256a2694abaa4f932f2bc80fad56c0d85102ce8a496263c28"
    end
  end

  def install
    bin.install "openanalysis"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/openanalysis --version")
  end
end
