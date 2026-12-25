class Openanalysis < Formula
  desc "Validator and converters for OpenAnalysis, an open format for DJ prep data"
  homepage "https://github.com/shcallaway/openanalysis"
  version "3.1.0"
  license "Apache-2.0"

  base = "https://github.com/shcallaway/openanalysis/releases/download/v#{version}/openanalysis-v#{version}"

  on_macos do
    on_arm do
      url "#{base}-aarch64-apple-darwin.tar.gz"
      sha256 "74e6d5ddc0fa7f9aa8d680541b623b917e40ab19244fcc75747631964b43f8d4"
    end
    on_intel do
      url "#{base}-x86_64-apple-darwin.tar.gz"
      sha256 "b27d7ea33fa46c9e8d77a113ce1f4b4a1e24354d5b187623abe041146dbb263f"
    end
  end

  on_linux do
    on_arm do
      url "#{base}-aarch64-unknown-linux-musl.tar.gz"
      sha256 "69f70de5aa3a57d0d4de31b65a7307ba41f8e2d78f85387712ac7005d09bdac1"
    end
    on_intel do
      url "#{base}-x86_64-unknown-linux-musl.tar.gz"
      sha256 "c822e5dfc1ed8e61f0b85d927157f0e367c4f9762ac5878b7e3fcb25e8050730"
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
