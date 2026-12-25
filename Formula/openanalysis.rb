class Openanalysis < Formula
  desc "Validator and converters for OpenAnalysis, an open format for DJ prep data"
  homepage "https://github.com/shcallaway/openanalysis"
  version "3.2.0"
  license "Apache-2.0"

  base = "https://github.com/shcallaway/openanalysis/releases/download/v#{version}/openanalysis-v#{version}"

  on_macos do
    on_arm do
      url "#{base}-aarch64-apple-darwin.tar.gz"
      sha256 "b2f38b9aead63c08b6954f60f0a7ee9ab7009495b16d349e564e77802827d49c"
    end
    on_intel do
      url "#{base}-x86_64-apple-darwin.tar.gz"
      sha256 "24421d809e69d2a42faf3e4335f75c667c8e073fa6e3ac9d29dd285b121a1ed8"
    end
  end

  on_linux do
    on_arm do
      url "#{base}-aarch64-unknown-linux-musl.tar.gz"
      sha256 "30d382f802b3dd98a0c486bcd4670830756db593cb744b218fe33ed05cf9d41f"
    end
    on_intel do
      url "#{base}-x86_64-unknown-linux-musl.tar.gz"
      sha256 "22431e86d1bf767b516f9c35d1ec5fb9597f548275dfcf023cb54295f2312673"
    end
  end

  def install
    bin.install "openanalysis"
    bin.install "openanalysis-analyze" if File.exist?("openanalysis-analyze")
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/openanalysis --version")
    assert_match version.to_s, shell_output("#{bin}/openanalysis-analyze --version") if (bin/"openanalysis-analyze").exist?
  end
end
