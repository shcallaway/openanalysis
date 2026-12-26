class Openanalysis < Formula
  desc "Validator and converters for OpenAnalysis, an open format for DJ prep data"
  homepage "https://github.com/shcallaway/openanalysis"
  version "3.4.0"
  license "Apache-2.0"

  base = "https://github.com/shcallaway/openanalysis/releases/download/v#{version}/openanalysis-v#{version}"

  on_macos do
    on_arm do
      url "#{base}-aarch64-apple-darwin.tar.gz"
      sha256 "dff30d7458ba3398caf1fea59d0f483d5c095e35755c3254ccfbf17c2160ca56"
    end
    on_intel do
      url "#{base}-x86_64-apple-darwin.tar.gz"
      sha256 "1fb33f3d8cd0b23a486eebcc43dfd939ef128411dce6530afa58e2aecf154e25"
    end
  end

  on_linux do
    on_arm do
      url "#{base}-aarch64-unknown-linux-musl.tar.gz"
      sha256 "36f71a0a5a26d92cf994a24d0014e977fb2eacc70ecfde68fb321a01de820e44"
    end
    on_intel do
      url "#{base}-x86_64-unknown-linux-musl.tar.gz"
      sha256 "9975bf8062f3095660a509a00418e0541421e400bd876738f61d1896062e412c"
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
