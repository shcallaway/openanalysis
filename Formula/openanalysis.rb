class Openanalysis < Formula
  desc "Validator and converters for OpenAnalysis, an open format for DJ prep data"
  homepage "https://github.com/shcallaway/openanalysis"
  version "2.0.0"
  license "Apache-2.0"

  base = "https://github.com/shcallaway/openanalysis/releases/download/v#{version}/openanalysis-v#{version}"

  on_macos do
    on_arm do
      url "#{base}-aarch64-apple-darwin.tar.gz"
      sha256 "8feaf46cbd324d8cdc53021ec18a24b06ec39752fc01b4c7f0c470440c82a11c"
    end
    on_intel do
      url "#{base}-x86_64-apple-darwin.tar.gz"
      sha256 "bf8555b8cfebdd14f9ec11a989586f150a3162a56761c8a0e6e43d46a62e4d70"
    end
  end

  on_linux do
    on_arm do
      url "#{base}-aarch64-unknown-linux-musl.tar.gz"
      sha256 "c67c71796d9c63633d67579ac5fc4e46ef7057dcef4b51a0de4fcf89c44da4d6"
    end
    on_intel do
      url "#{base}-x86_64-unknown-linux-musl.tar.gz"
      sha256 "f72d6b74df069b2a4209e0d215d64c9e4892c6d7257df26ce24bb7a81b355a29"
    end
  end

  def install
    bin.install "openanalysis"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/openanalysis --version")
  end
end
