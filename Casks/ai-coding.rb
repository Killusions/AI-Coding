cask "ai-coding" do
  version "0.1.3"
  sha256 :no_check

  url "https://github.com/Killusions/ai-coding/releases/download/v#{version}/ai-coding-macos-arm64.tar.gz"
  name "AI Coding (Beta)"
  desc "Native OpenCode workspace with editable diffs and the Terminaste terminal"
  homepage "https://github.com/Killusions/ai-coding"

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "AI Coding (Beta).app"

  caveats <<~EOS
    Install OpenCode and connect your provider before starting AI Coding.
    This beta is ad hoc signed and has not been notarized by Apple.
  EOS
end
