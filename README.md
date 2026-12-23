<img src="assets/ai-coding.png" width="88" alt="AI Coding app icon">

# Killusions' AI Coding (KAC)

**AI Coding (Beta)** puts your coding threads, terminal and editable diffs in one native Mac window. Ask OpenCode for a change, review it line by line and run the project without leaving the conversation.

![Dark mode showing linked issues and pull requests in the sidebar, an OpenCode conversation, an editable diff and two Terminaste command blocks](assets/ai-coding-demo.png)

Based on the Rust version of [OpenCode Desktop](https://github.com/anomalyco/opencode/tree/dev/packages/desktop), built with [Rune](https://github.com/anomalyco/rune). The workflow takes inspiration from [T3 Code](https://github.com/pingdotgg/t3code) and includes the [Terminaste](https://github.com/Killusions/terminaste) terminal.

## Work across threads

- **Pick up where you left off.** Restore your workspace, pin active threads, snooze a conversation or settle it when you're done.
- **Review better diffs.** Switch between unified, split and combined views. Edit a change in place, search and replace across a file, or drag over line numbers to add a comment to your next prompt.
- **Run commands alongside the chat.** Open the terminal below the conversation or give it a thread of its own. Each command gets a block with its output, duration and exit status.
- **Follow a change through review.** Link issues, pull requests and merge requests, watch checks and manage branches and worktrees from the same window.

## Install on Apple silicon

AI Coding includes the [OpenCode](https://opencode.ai/docs/) server. Connect a provider in Settings or use your existing local OpenCode accounts.

```sh
brew tap killusions/ai-coding https://github.com/Killusions/ai-coding
brew trust --cask killusions/ai-coding/ai-coding
brew install --cask killusions/ai-coding/ai-coding
```

Or download `ai-coding-macos-arm64.tar.gz` and its `.sha256` file from the [latest release](https://github.com/Killusions/ai-coding/releases/latest). In the download folder, run `shasum -a 256 -c ai-coding-macos-arm64.tar.gz.sha256`, unpack the archive and move **AI Coding (Beta).app** to Applications.

The beta is ad hoc signed and isn't notarized by Apple. If macOS blocks it, verify the download and use **System Settings → Privacy & Security → Open Anyway**.

To update, run `brew upgrade --cask ai-coding`.

## Get started

Choose **New session** and pick a project. Use **New terminal thread** to open a shell in a project or your home directory. The terminal button above a conversation toggles its bottom panel.

For linked items, sign in with `gh` or `glab`. Save the hosts you use in `~/Library/Application Support/ai-coding-rune/forge-hosts.json` and restart the app:

```json
{"github.com": "GitHub", "gitlab.com": "GitLab"}
```

## Build from source

With Rust, the Xcode command line tools and the official Node.js 24 distribution installed, run `bash tools/release/macos`. The app is in `target/release/` and the archive and checksum are in `dist/`.

## License

[MIT](LICENSE). See [third-party notices](THIRD_PARTY_NOTICES.md) for bundled components.
