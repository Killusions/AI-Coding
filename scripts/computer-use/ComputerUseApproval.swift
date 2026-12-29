import AppKit
import ApplicationServices
import ScreenCaptureKit

func accessibilityWorks() -> Bool {
    guard AXIsProcessTrusted() else { return false }
    let finder = NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.finder").first
    let target = AXUIElementCreateApplication(finder?.processIdentifier ?? getppid())
    AXUIElementSetMessagingTimeout(target, 1)
    var role: CFTypeRef?
    return AXUIElementCopyAttributeValue(target, kAXRoleAttribute as CFString, &role) == .success
        && role as? String == kAXApplicationRole
}

// Sample a single small frame in memory. A permission flag alone can survive an ad hoc update.
final class FrameProbe: NSObject, SCStreamOutput {
    let result = AsyncStream<Bool>.makeStream(bufferingPolicy: .bufferingNewest(1))

    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen, let image = sample.imageBuffer,
              CVPixelBufferLockBaseAddress(image, .readOnly) == kCVReturnSuccess else { return }
        defer { CVPixelBufferUnlockBaseAddress(image, .readOnly) }
        guard let base = CVPixelBufferGetBaseAddress(image) else { return }
        let stride = CVPixelBufferGetBytesPerRow(image)
        let first = base.load(as: UInt32.self) & 0x00ffffff
        for y in 0..<CVPixelBufferGetHeight(image) {
            for x in 0..<CVPixelBufferGetWidth(image) {
                if base.load(fromByteOffset: y * stride + x * 4, as: UInt32.self) & 0x00ffffff != first {
                    result.continuation.yield(true)
                    result.continuation.finish()
                    return
                }
            }
        }
    }
}

func screenWorks() async -> Bool {
    guard CGPreflightScreenCaptureAccess() else { return false }
    do {
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        guard let display = content.displays.first(where: { $0.displayID == CGMainDisplayID() }) else { return false }
        let config = SCStreamConfiguration()
        config.width = 96
        config.height = 54
        config.pixelFormat = kCVPixelFormatType_32BGRA
        config.showsCursor = false
        let filter = SCContentFilter(display: display, excludingWindows: [])
        let stream = SCStream(filter: filter, configuration: config, delegate: nil)
        let probe = FrameProbe()
        try stream.addStreamOutput(probe, type: .screen, sampleHandlerQueue: .global())
        try await stream.startCapture()
        let timeout = probe.result.continuation
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) { timeout.finish() }
        let visible = await probe.result.stream.first { $0 } == true
        try? await stream.stopCapture()
        return visible
    } catch {
        return false
    }
}

enum RepairState {
    case missingBoth, missingAccessibility, missingScreen, done

    static func checked(accessibility: Bool, screen: Bool) -> Self {
        switch (accessibility, screen) {
        case (true, true): .done
        case (true, false): .missingScreen
        case (false, true): .missingAccessibility
        case (false, false): .missingBoth
        }
    }
}

@MainActor
final class PermissionRepair: NSObject {
    private let alert = NSAlert()

    @objc private func openSettings(_ sender: NSButton) {
        let pane = sender === alert.buttons[0] ? "Accessibility" : "ScreenCapture"
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_\(pane)") {
            NSWorkspace.shared.open(url)
        }
    }

    @objc private func cancel(_ sender: NSButton) { exit(0) }

    private func update(_ state: RepairState) {
        alert.informativeText = """
        Open System Settings → Privacy & Security. Both permissions are checked automatically.

        • Accessibility: \(state == .missingScreen ? "Working" : "Needs repair")
          Allows clicks and keyboard input.
        • Screen & System Audio Recording: \(state == .missingAccessibility ? "Working" : "Needs repair")
          Allows screenshots. On older macOS, look for Screen Recording.

        For each permission marked “Needs repair”:
        1. Select AI Coding (Beta) and click − to remove it, even if the switch is on.
        2. Click +, press ⇧⌘G and enter ~/Applications. Choose AI Coding (Beta) and turn it on.
        3. If macOS requires a restart, quit and reopen AI Coding (Beta).
        """
        alert.layout()
    }

    func show(_ initial: RepairState, parent: pid_t) async {
        guard initial != .done, getppid() == parent else { return }
        NSApp.setActivationPolicy(.accessory)
        if let bundle = NSRunningApplication(processIdentifier: parent)?.bundleURL {
            alert.icon = NSWorkspace.shared.icon(forFile: bundle.path)
        }
        alert.messageText = "Restore Computer Use permissions"
        for title in ["Open Accessibility", "Open Screen Recording"] {
            let button = alert.addButton(withTitle: title)
            button.target = self
            button.action = #selector(openSettings(_:))
        }
        let dismiss = alert.addButton(withTitle: "Cancel")
        dismiss.keyEquivalent = "\u{1b}"
        dismiss.target = self
        dismiss.action = #selector(cancel(_:))
        update(initial)
        alert.window.hidesOnDeactivate = false
        alert.window.center()
        alert.window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)

        var state = initial
        while state != .done {
            try? await Task.sleep(nanoseconds: 2_000_000_000)
            guard getppid() == parent else { return }
            let accessibility = await Task.detached { accessibilityWorks() }.value
            // Avoid repeated captures while only Accessibility is missing. Verify a fresh frame before closing.
            let screen = !accessibility && state == .missingAccessibility && CGPreflightScreenCaptureAccess()
                ? true : await screenWorks()
            let next = RepairState.checked(accessibility: accessibility, screen: screen)
            if next != state && next != .done { update(next) }
            state = next
        }
    }
}

// Like the embedded driver, this direct child inherits the desktop app's TCC identity.
if let mode = CommandLine.arguments.dropFirst().first {
    if mode == "--startup" || mode == "--probe" {
        let parent = getppid()
        let timeout = DispatchWorkItem { exit(1) }
        DispatchQueue.main.asyncAfter(deadline: .now() + 12, execute: timeout)
        Task { @MainActor in
            var accessibility = accessibilityWorks()
            var screen = await screenWorks()
            if !accessibility || !screen {
                try? await Task.sleep(nanoseconds: 1_000_000_000)
                accessibility = accessibilityWorks()
                screen = await screenWorks()
            }
            timeout.cancel()
            if mode == "--probe" {
                print(accessibility, screen)
            } else {
                let repair = PermissionRepair()
                await repair.show(.checked(accessibility: accessibility, screen: screen), parent: parent)
                withExtendedLifetime(repair) {}
            }
            exit(0)
        }
        NSApplication.shared.run()
        exit(0)
    }
    guard mode == "--status" || mode == "--grant" else { exit(1) }
    if mode == "--grant" {
        let pane: String?
        if !AXIsProcessTrusted() {
            let prompt = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
            _ = AXIsProcessTrustedWithOptions([prompt: true] as CFDictionary)
            pane = "Accessibility"
        } else if !CGPreflightScreenCaptureAccess() {
            pane = CGRequestScreenCaptureAccess() ? nil : "ScreenCapture"
        } else {
            pane = nil
        }
        if let pane, let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_\(pane)") {
            NSWorkspace.shared.open(url)
        }
    }
    print(AXIsProcessTrusted(), CGPreflightScreenCaptureAccess())
    exit(0)
}

struct Request: Decodable {
    let pid: Int32?
    let bundle: String?
    let thread: String
    let allowed: Set<String>
}

let request = try JSONDecoder().decode(Request.self, from: FileHandle.standardInput.readDataToEndOfFile())
let workspace = NSWorkspace.shared
let preferences = UserDefaults(suiteName: "local.aicoding.rune")!
let approvals = "AICodingApprovedApps"

func target() -> URL? {
    if let pid = request.pid {
        return NSRunningApplication(processIdentifier: pid)?.bundleURL?.resolvingSymlinksInPath()
    }
    guard let bundle = request.bundle else { return nil }
    return workspace.urlForApplication(withBundleIdentifier: bundle)?.resolvingSymlinksInPath()
}

guard let url = target(), let id = Bundle(url: url)?.bundleIdentifier,
      request.bundle == nil || request.bundle == id else { exit(1) }

let identity = "\(id):\(url.path)"
var saved = Set(preferences.stringArray(forKey: approvals) ?? [])
if !request.allowed.contains(identity) && !saved.contains(identity) {
    let app = NSApplication.shared
    app.setActivationPolicy(.accessory)
    let alert = NSAlert()
    alert.messageText = "Allow AI Coding to view and control \(url.deletingPathExtension().lastPathComponent)?"
    alert.informativeText = "\(url.path)\n\nThread: \(request.thread)\nAllow applies to this thread’s current session. Always Allow applies across sessions and threads."
    alert.icon = workspace.icon(forFile: url.path)
    alert.addButton(withTitle: "Deny")
    alert.addButton(withTitle: "Allow")
    alert.addButton(withTitle: "Always Allow")
    app.activate(ignoringOtherApps: true)
    let choice = alert.runModal()
    guard choice == .alertSecondButtonReturn || choice == .alertThirdButtonReturn,
          target() == url else { exit(1) }
    if choice == .alertThirdButtonReturn {
        saved = Set(preferences.stringArray(forKey: approvals) ?? [])
        saved.insert(identity)
        preferences.set(Array(saved), forKey: approvals)
    }
}
FileHandle.standardOutput.write(try JSONEncoder().encode(identity))
