<p align="center">
  <img src="assets/icon.png" alt="ProcessSangam" width="96" />
</p>

# ProcessSangam

An IntelliJ-inspired desktop process launcher and live console log viewer for running multiple microservices, frontend dev servers, databases, and messaging infrastructure (Java / Spring Boot, Node.js, Kafka, Docker Compose, Python, or custom shell commands) from a single window.

Built with **Tauri v2**, **Rust**, **React**, **TypeScript**, and **Vite**.

---

## Why ProcessSangam?

When working on multi-service applications, juggling half a dozen terminal tabs—remembering commands, working directories, ports, and hunting through scrolled-off stack traces—gets exhausting. ProcessSangam keeps all your project commands organized on the left and gives you a fast, searchable, IntelliJ-style console on the right.

## Features

### Left Process Registry & Stack Management
- **Project Groups:** Organize services by project or stack with collapsible headers and **Start Group** / **Stop Group** controls.
- **Drag-and-Drop Reordering:** Drag service cards to keep frequently used processes at the top and less used ones at the bottom; group startup order follows your arrangement.
- **Clear Status Distinction:** Running, starting, and crashed services stand out with colored accent borders while stopped services stay subtly dimmed.
- **One-Click Run / Stop / Restart:** Prominent **Start** / **Stop** buttons right on each service card.
- **Right-Click Context Menu:** Right-click any process card to **Edit Process...** (including **Delete Process**), **Start / Stop / Restart**, **Pop Out Console**, **Show in Explorer** (**Reveal in Finder** on macOS), or **Open Terminal** in that service's working directory.
- **Multi-Line Commands:** Write multiple commands on separate lines in the **Command** box and they automatically chain with `&&` (e.g. `mvn compile` followed by `mvn spring-boot:run`), with line continuation (`^` on Windows, `\` on macOS/Linux) and `#` comment support.
- **Live PID & Port Tracking:** Displays shell and child PIDs (click to copy), live listening TCP ports, uptime, unread error badges, and a 1-click **Kill Port** button to clear stuck ports.
- **Reliable Process Tree Cleanup:** Stops the whole process tree so background `java` / `node` processes do not linger: on Windows via `taskkill /T /F` plus child/port PID cleanup, on macOS and Linux by signalling the service's process group (`SIGTERM`, then `SIGKILL`).

### Reusable Commands & Scripts (One-Off Tasks)
- **Services vs. Commands:** The sidebar has separate **Services** and **Commands** tabs. Commands (one-off tasks like deleting a dev database, sending a Kafka message, or running a maintenance script) live in the same per-workspace config as services, but **Start All**, **Start Selected**, **Start Group**, and **Stop All** never launch them.
- **Inline Commands or Script Files:** Save an inline command/script or browse to a `.ps1`, `.sh`, `.zsh`, `.bat`, `.cmd`, `.py`, or `.js` file with optional arguments. Multi-line PowerShell/Bash scripts are preserved as-is instead of being chained with `&&`.
- **Cross-Platform Shells (Windows & macOS/Linux):** Choose **Auto**, **PowerShell** (`pwsh` → Windows PowerShell fallback), **CMD**, **Bash** (Git Bash on Windows), **Zsh**, or **sh**. Auto detects the runner from the script extension and keeps the platform default for inline commands.
- **Parameters, Stdin & Pre-Run Review:** Use `{{name}}` or `{{name:default}}` placeholders in the command, stdin payload, or environment values. Commands with parameters, a stdin payload, a confirmation flag, or a destructive flag open a **Run Command** modal with inputs, editable resolved command/stdin, and a live **Run in Terminal** escape hatch. A configured stdin payload is piped to the child and closed on EOF (handy for `kafka-console-producer`, SQL scripts, etc.). When no payload is configured, stdin stays open while the command runs and the console shows a **Stdin** bar — type a response and press `Enter` to answer interactive prompts (e.g. database passwords or confirmations), or click **EOF** to close stdin. For interactive tools that require a real terminal/TTY, use **Run in External Terminal**.
- **One-Click Run & Results:** Run commands with no inputs in one click. The console header shows **READY / RUNNING / SUCCEEDED / FAILED**, last-run duration, exit code, shell badge, and description; **Clear previous output on each run**, **Confirm before running**, and **Mark as destructive** are configurable per command.
- **Quick Command Palette (`Ctrl+K` / `⌘K`):** Fuzzy-search workspace commands by name, group, description, shell, or script; press `Enter` to run, or `Shift+Enter` to open with edits.
- **Script Discovery:** **Scan Folder** now also discovers local `.ps1`, `.sh`, `.zsh`, `.bat`, and `.cmd` scripts as importable Commands (up to 3 levels deep).
- **Run Metadata in localStorage:** Last-run summaries and per-command parameter history are stored locally so running commands never dirties your Git-tracked `processsangam.json`.

### IntelliJ-Style Console Viewer
- **Virtualized 60fps Viewport:** Handles up to 25,000 buffered log lines per service with ANSI color rendering, optional timestamps (hidden by default; toggle with **Time**), and soft line wrapping (**Wrap**).
- **Smart Auto-Scroll & Scroll Lock:** Follows the latest output automatically, pauses when you scroll up to inspect an error (with a floating **Jump to Bottom** button), or locks explicitly via **Auto-Scroll / Scroll Locked**.
- **Find & Grep Filter (`Ctrl+F` / `⌘F`):** Search with Match Case (`Aa`), Regular Expressions (`.*`), Prev/Next match navigation, match counter, and **Filter Only** (grep) mode.
- **Level Filtering & Error Helpers:** Filter by `All`, `Errors`, or `Warn+Err`, jump between error blocks (`Prev Err` / `Next Err`), or copy error stack traces in one click via **Copy Last Error** and **Copy Errors**.
- **Clean Selection & Right-Click Copy:** Line numbers and timestamps are excluded from text selection—select any log text and press `Ctrl+C` (`⌘C` on macOS) or right-click for **Copy**, **Copy Lines** (copies all full lines touched by your selection), **Copy Error Block**, **Find in Console**, or **Clear Console**.
- **Pop-Out Windows:** Detach any service console into a separate larger window for multi-monitor debugging.

### Global & Workspace Configuration
- **Global Profile:** Stores personal services in `services.json` in the app's data folder: `%APPDATA%\com.venkatsalem.processsangam\` on Windows, `~/Library/Application Support/com.venkatsalem.processsangam/` on macOS, `~/.config/com.venkatsalem.processsangam/` on Linux.
- **Workspace Mode (`processsangam.json`):** Open any project folder to store services directly in `<workspace>\processsangam.json` with automatic relative `cwd` paths (Git-friendly for sharing with teammates), or pass a workspace path as a CLI argument on launch. Existing workspaces that still use the legacy `multi-service-console.json` filename keep loading and saving in place.
- **Workspace Scanner:** Scan a folder up to 3 levels deep to auto-discover `package.json` scripts, Maven (`pom.xml`), Gradle (`build.gradle`), `docker-compose.yml`, and Django (`manage.py`) services.
- **JSON Import / Export & Themes:** Export or import service lists as JSON and switch between **System**, **Light**, and **Dark** themes.

---

## Getting Started

### Prerequisites
- [Node.js](https://nodejs.org/) (v20+ recommended)
- [Rust](https://rustup.rs/) (`rustup` / `cargo` stable)
  - **Windows:** Microsoft Visual Studio C++ Build Tools (Desktop development with C++) & WebView2 Runtime
  - **macOS:** Xcode Command Line Tools (`xcode-select --install`)

### Run From Source

```bash
git clone https://github.com/venkatsalem/ProcessSangam.git
cd ProcessSangam
npm install
npm run tauri dev
```

For frontend-only Vite hot-reload:

```bash
npm run dev
```

### Build Production Bundle

```bash
npm run tauri build
```

Builds the native release executable and platform installer/app bundle under `src-tauri/target/release/`.

### Desktop Shortcuts & Clean Build (Windows & macOS)

Create desktop and app-menu shortcuts (automatically runs a Tauri release build if not built yet):

```bash
npm run shortcut                   # Desktop + Start Menu (Windows) or /Applications + Desktop alias (macOS)
npm run shortcut -- --build        # Force rebuild before creating/updating shortcuts
npm run shortcut -- --desktop      # Desktop shortcut/alias only
npm run shortcut -- --startmenu    # Start Menu shortcut only (Windows)
npm run shortcut -- --applications # Install into /Applications only (macOS)
```

Clean build artifacts:

```bash
npm run clean                      # Remove dist and Rust build artifacts (src-tauri/target)
npm run clean -- --keep-rust       # Remove dist/ bundles while keeping Rust target cache
```

### macOS Notes

The `.app` bundle built locally under `src-tauri/target/release/bundle/macos/ProcessSangam.app` is unsigned by default, so the first launch may require right-click → **Open**.

Services use the environment of your login shell (`PATH`, `JAVA_HOME`, nvm, SDKMAN, …) on macOS/Linux, so commands work the same as in Terminal even when the app is launched from Finder or the Dock. Auto-shell inline services keep the platform default (CMD on Windows, `/bin/sh` on macOS/Linux) and chain multi-line commands with `&&` (line continuation `\` on macOS/Linux, `^` on Windows). Commands can explicitly select PowerShell, CMD, Bash (Git Bash on Windows), Zsh, or sh to run full multi-line scripts unchanged.

---

## Workspace Config Format

Workspace configs live at `<workspace>/processsangam.json` and support relative `cwd` paths:

```json
{
  "version": 1,
  "services": [
    {
      "id": "order-service",
      "name": "Order Service",
      "group": "Backend",
      "type": "java",
      "command": "mvn compile\nmvn spring-boot:run",
      "cwd": "./order-service",
      "ports": [8081],
      "readyPattern": "Started .*Application in"
    },
    {
      "id": "web-ui",
      "name": "Web UI",
      "group": "Frontend",
      "type": "node",
      "command": "npm run dev",
      "cwd": "./web-ui",
      "ports": [5173]
    }
  ]
}
```

---

## Project Structure

```text
ProcessSangam/
├── assets/                  # App icon source plus generated PNG/ICO
├── shared/                  # Shared TypeScript API and interfaces
│   ├── api.ts
│   └── types.ts
├── src/                     # React frontend
│   ├── App.tsx              # Main shell, top bar, workspace switcher, pop-out mode
│   ├── components/          # Sidebar, console panes, forms and modals
│   ├── lib/                 # Typed Tauri IPC client
│   ├── utils/               # Font and platform helpers
│   └── styles.css           # Light/Dark themes & layout styles
├── src-tauri/               # Rust backend and Tauri configuration
│   ├── src/                 # Process lifecycle, workspace scanning, IPC commands
│   ├── icons/               # Generated platform icon set
│   ├── build.rs
│   └── tauri.conf.json
└── scripts/
    ├── clean.mjs            # Removes frontend and Rust build artifacts
    └── create-shortcut.mjs  # Windows Desktop & Start Menu shortcut generator
```

---

## Contributing

Contributions, bug reports, and feature ideas are welcome!

1. Fork the repository and create a feature branch.
2. Run `npm run build` to verify the TypeScript and Vite production builds pass cleanly, then `npm run tauri build` to verify the native app and installer bundle.
3. Open a pull request with a clear description of your change.

## License

Licensed under the [MIT License](LICENSE).
