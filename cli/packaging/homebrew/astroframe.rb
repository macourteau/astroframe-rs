class Astroframe < Formula
  desc "Convert FITS and XISF astronomical image frames, and show what they hold"
  homepage "https://github.com/macourteau/astroframe-rs"
  version "@VERSION@"
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    on_arm do
      url "@RELEASE@/astroframe-@VERSION@-aarch64-apple-darwin.tar.gz"
      sha256 "@SHA256:astroframe-@VERSION@-aarch64-apple-darwin.tar.gz@"
    end
    on_intel do
      url "@RELEASE@/astroframe-@VERSION@-x86_64-apple-darwin.tar.gz"
      sha256 "@SHA256:astroframe-@VERSION@-x86_64-apple-darwin.tar.gz@"
    end
  end

  on_linux do
    on_arm do
      url "@RELEASE@/astroframe-@VERSION@-aarch64-unknown-linux-musl.tar.gz"
      sha256 "@SHA256:astroframe-@VERSION@-aarch64-unknown-linux-musl.tar.gz@"
    end
    on_intel do
      url "@RELEASE@/astroframe-@VERSION@-x86_64-unknown-linux-musl.tar.gz"
      sha256 "@SHA256:astroframe-@VERSION@-x86_64-unknown-linux-musl.tar.gz@"
    end
  end

  def install
    bin.install "astroframe"
    man1.install Dir["man/*.1"]
    bash_completion.install "completions/astroframe.bash" => "astroframe"
    zsh_completion.install "completions/_astroframe"
    fish_completion.install "completions/astroframe.fish"
    pwsh_completion.install "completions/_astroframe.ps1"
    doc.install "licenses"
  end

  test do
    card = ->(key, value) { "#{key.ljust(8)}= #{value.rjust(20)}".ljust(80) }
    header = [["SIMPLE", "T"], ["BITPIX", "8"], ["NAXIS", "2"], ["NAXIS1", "4"], ["NAXIS2", "3"]]
    (testpath/"frame.fits").binwrite(
      "#{header.map(&card).join}END".ljust(2880) + "\x01" * 12 + "\0" * 2868,
    )
    system bin/"astroframe", "convert", "frame.fits", "--to", "xisf"
    assert_match "4 x 3", shell_output("#{bin}/astroframe info frame.xisf")
  end
end
