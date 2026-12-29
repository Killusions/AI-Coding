cask "ai-coding" do
  version "0.4.2"
  sha256 :no_check

  url "https://github.com/Killusions/ai-coding/releases/download/v#{version}/ai-coding-macos-arm64.tar.gz"
  name "AI Coding (Beta)"
  desc "Native OpenCode workspace with editable diffs and the Terminaste terminal"
  homepage "https://github.com/Killusions/ai-coding"

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "AI Coding (Beta).app"

  caveats <<~EOS
    AI Coding includes OpenCode. Connect your provider in Settings.
    This beta is ad hoc signed and has not been notarized by Apple.

    Remove quarantine after installing or updating:
      xattr -dr com.apple.quarantine "/Applications/AI Coding (Beta).app"
  EOS
end
