class Openanalysis < Formula
  desc "Validator and converters for OpenAnalysis, an open format for DJ prep data"
  homepage "https://github.com/shcallaway/openanalysis"
  version "1.3.0"
  license "Apache-2.0"

  base = "https://github.com/shcallaway/openanalysis/releases/download/v#{version}/openanalysis-v#{version}"

  on_macos do
    on_arm do
      url "#{base}-aarch64-apple-darwin.tar.gz"
      sha256 "f2eb28d66939885076c28bc60412a52d372e202e7cd9b83decc3abc2bbf921dd"
    end
    on_intel do
      url "#{base}-x86_64-apple-darwin.tar.gz"
      sha256 "8aa413583438740bd500c447bfb3562f0fab6e760b5aaa49e0a8da384b4c95e2"
    end
  end

  on_linux do
    on_arm do
      url "#{base}-aarch64-unknown-linux-musl.tar.gz"
      sha256 "6fc27ab9381931e8927cf2fceb0b0440f9478c7b261caf2372a170e96c17b1c3"
    end
    on_intel do
      url "#{base}-x86_64-unknown-linux-musl.tar.gz"
      sha256 "bf58aacdb2ad9a73c1d9a0a8d51354424e5e78a2729f8f4536e3fb8f970a49b3"
    end
  end

  def install
    bin.install "openanalysis"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/openanalysis --version")
  end
end
