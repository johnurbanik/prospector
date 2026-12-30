# Install Prospector

One executable includes the browser interface, local decision engine, MCP server and chat skill. Source builds work before a public release. The downloads and Homebrew commands below require a published version and tap.

## Try a build

From a source checkout with stable Rust installed:

```sh
cargo install --locked --path crates/prospector-cli
prospector doctor
prospector studio --open
```

For offline use, choose **Local capture**. To use a model, install your chosen Codex, Claude Code or Pi CLI and sign in separately. Use `prospector studio --port 0` to print a local address without opening a window. Keep the private port on loopback. Use `prospector decision` or `prospector mcp` for headless workflows.

## Homebrew on Mac and Linux

After publication, install and test the package in the [Homebrew tap](https://docs.brew.sh/Taps).

```sh
brew install johnurbanik/tap/prospector
brew test johnurbanik/tap/prospector
prospector doctor
prospector studio --open
```

Upgrade with `brew upgrade johnurbanik/tap/prospector`. Remove the executable with `brew uninstall johnurbanik/tap/prospector`.

## Manual downloads

Choose an archive and SHA256SUMS from the same [release](https://github.com/johnurbanik/prospector/releases). Check the complete file name and SHA-256 before extracting.

| Machine | Archive suffix | Native release tests |
| --- | --- | --- |
| Linux x86-64 | linux-x64.tar.gz | Ubuntu 22.04 and 24.04 |
| Linux ARM64 | linux-arm64.tar.gz | Ubuntu 22.04 and 24.04 |
| Apple Silicon | macos-arm64.zip | macOS 15 and 26 |
| Intel Mac | macos-x64.zip | macOS 15 and 26 |
| Windows x64 | windows-x64.zip | Windows Server 2025 |

Linux packages target glibc. Use `uname -m` to distinguish x86_64 from aarch64 or arm64. Linux users can check an archive with `sha256sum FILE`, Mac users with `shasum -a 256 FILE`, and Windows users with `Get-FileHash FILE`. Compare the printed digest against SHA256SUMS.

On Mac, extract the ZIP with Archive Utility. Public releases contain a Developer ID signed executable submitted to Apple for notarization. A first launch may require internet access for verification. If macOS rejects the download, verify the release rather than overriding Gatekeeper. On Linux, extract with `tar -xzf FILE` in a new folder. From the extracted folder on either OS:

```sh
mkdir -p "$HOME/.local/bin"
install -m 0755 prospector "$HOME/.local/bin/prospector"
export PATH="$HOME/.local/bin:$PATH"
prospector doctor
prospector studio --open
```

Keep that directory on your PATH in future shells. On Windows extract the ZIP and run `.\prospector.exe studio --open` from PowerShell. Stop Studio and any MCP processes before replacing the executable.

Your decisions remain in `~/.prospector/workspaces` or the absolute directory named by `PROSPECTOR_WORKSPACES`. Export important workspaces before an upgrade. The package never installs example data into your workspace. Use a full path to the executable in chat hosts that have a different PATH. To install the embedded skill in a trusted project, run `prospector skill install codex .`, replacing `codex` with `claude` or `pi` as needed. Configure the host to launch `prospector mcp`.

## Release procedure for maintainers

1. Rehearse **Native release candidate** on a branch. Only version tags run Developer ID signing. Branch output is an unsigned rehearsal. Require the native checks on the exact release commit and real Safari acceptance on Mac before distribution.
2. Configure the protected Actions environment `mac-signing` for approved release tags with reviewers. Set variable `APPLE_IDENTITY` to the full Developer ID Application identity. Set environment secrets `CERT_P12_B64`, `CERT_PASSWORD`, `ASC_KEY_B64`, `ASC_KEY_ID` and `ASC_ISSUER`. Use the base64 representations of the exported signing certificate with private key and the App Store Connect API key. Keep all signing material out of the checkout. Follow [Apple's notarization instructions](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution).
3. Dispatch the workflow against a reviewed, protected tag matching the workspace version, for example `gh workflow run release.yml --ref v0.3.0`. Five native jobs produce archives. The signing jobs require timestamped hardened-runtime signatures and accepted Apple submissions. Distribute the exact submitted Mac ZIPs.
4. Require the final **verified** job. It follows nine clean-runner package checks, including v3 workspace upgrade, undo, executable removal and a local tap installation on Macs and both Ubuntu 24.04 architectures. Test a downloaded Mac ZIP on a different machine with normal Gatekeeper settings.
5. With separate publication approval, attach the five archives and SHA256SUMS from **verified-release** to the matching GitHub release. Place the generated `prospector.rb` in `Formula/` in `johnurbanik/homebrew-tap` after the release assets are available. Repeat the public Homebrew commands on clean systems. The workflow does not publish or change the tap automatically.
