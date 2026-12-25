class Openanalysis < Formula
  desc "Validator and converters for OpenAnalysis, an open format for DJ prep data"
  homepage "https://github.com/shcallaway/openanalysis"
  version "3.0.0"
  license "Apache-2.0"

  base = "https://github.com/shcallaway/openanalysis/releases/download/v#{version}/openanalysis-v#{version}"

  on_macos do
    on_arm do
      url "#{base}-aarch64-apple-darwin.tar.gz"
      sha256 "fb9cf5b891b943c0b785830ae70f5008aaf9cf6de4d048bf99ae5ee9183df6da"
    end
    on_intel do
      url "#{base}-x86_64-apple-darwin.tar.gz"
      sha256 "ab0e89b181dd3d86073438899e7bd663dfd017fd51cb032ddf05ffd754dbadcb"
    end
  end

  on_linux do
    on_arm do
      url "#{base}-aarch64-unknown-linux-musl.tar.gz"
      sha256 "047c130c2a9a8b0a15bf5371f2afe23d1e6aee0a254b204f5293e87ff669f1a1"
    end
    on_intel do
      url "#{base}-x86_64-unknown-linux-musl.tar.gz"
      sha256 "7b078081e2e923a2ca3c037fc5b614446d2f13ec00dc569f585d5358f0b06c89"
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
