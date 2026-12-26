class Openanalysis < Formula
  desc "Validator and converters for OpenAnalysis, an open format for DJ prep data"
  homepage "https://github.com/shcallaway/openanalysis"
  version "3.3.0"
  license "Apache-2.0"

  base = "https://github.com/shcallaway/openanalysis/releases/download/v#{version}/openanalysis-v#{version}"

  on_macos do
    on_arm do
      url "#{base}-aarch64-apple-darwin.tar.gz"
      sha256 "986fb20e65bcd691c12b8eb6da80d929de0f410642dab17551b58c2ba19e7732"
    end
    on_intel do
      url "#{base}-x86_64-apple-darwin.tar.gz"
      sha256 "f6df0c7facc5f3fc07b13225029e5de548472e1e41ea7bb358eeb94206df6811"
    end
  end

  on_linux do
    on_arm do
      url "#{base}-aarch64-unknown-linux-musl.tar.gz"
      sha256 "37b7ffc20cb6cc0e641f914de276e6572d1bb8d8ff6b2437aed106a6eaae3f1f"
    end
    on_intel do
      url "#{base}-x86_64-unknown-linux-musl.tar.gz"
      sha256 "8fb7ea46d493a966e86c6733b381aad0398f4ea48e0d9dcb3811fbbd8b0e9697"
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
