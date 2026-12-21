# Windows-Native IronRDP Install And Use

This fork ships Windows deployment artifacts from `build.ps1 -Mode package` and
`build.ps1 -Mode publish`. A target machine does not need the source repo to run
the native client package.

The current Windows release set includes:

- a portable bundle zip
- a signed `MSIX` package
- a signed `MSI` package
- an `App Installer` descriptor when `build.ps1` is given a release repo/tag
- a signing certificate `.cer` when a self-signed test certificate is used

## Package contents

A packaged artifact root contains:

- `build-manifest.json`
- `client/ironrdp-client.exe`
- `ffi/DevolutionsIronRdp.dll` when the native FFI build is present
- `docs/windows-native-install.md`
- `tools/Install-IronRdpPackage.ps1`
- `tools/Invoke-IronRdpSmokeTest.ps1`
- `tools/Invoke-HyperVInstallerTest.ps1`
- `tools/Invoke-HyperVLiveConnectTest.ps1`
- `tools/Invoke-HyperVE2ESuite.ps1`

`build.ps1` also emits:

- a deployment zip under the machine-scoped `bundles/` directory
- installer artifacts under the sibling `installers/` directory

## Prerequisites

- Windows x64
- Open a PowerShell 7+ session when using the helper scripts

Package and publish builds now embed a static MSVC CRT for the native Windows
artifacts, so the portable bundle no longer assumes the Visual C++
Redistributable is preinstalled on the target machine.

## Install from a packaged artifact root or bundle

If you extracted or copied the packaged artifact root to a machine:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\tools\Install-IronRdpPackage.ps1
```

Default install location:

- per-user: `%LOCALAPPDATA%\Programs\IronRDP`

Useful options:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\tools\Install-IronRdpPackage.ps1 -Force
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\tools\Install-IronRdpPackage.ps1 -AllUsers -Force
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\tools\Install-IronRdpPackage.ps1 -CreateDesktopShortcut
```

The installer writes:

- `Start-IronRdpClient.ps1`
- `ironrdp-client.cmd`

into the install root for easier launching.

If you have the portable bundle zip instead of the unpacked package root:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\Install-IronRdpPackage.ps1 -BundlePath .\IronRDP-DTM-WORK-0.0.0-dev-portable.zip -Force
```

## Install from MSI

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\Install-IronRdpPackage.ps1 -InstallerPath .\IronRDP.msi
```

Default install location:

- all users: `%ProgramFiles%\IronRDP`

## Install from MSIX

If the package is signed with a self-signed test certificate, import the
matching `.cer` through the same helper:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\Install-IronRdpPackage.ps1 -InstallerPath .\IronRDP.msix -CertificatePath .\IronRDP-test-signing.cer
```

If `build.ps1` also emitted an `.appinstaller` file, install from that instead
to enable App Installer-managed upgrades:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\Install-IronRdpPackage.ps1 -InstallerPath .\IronRDP.appinstaller -CertificatePath .\IronRDP-test-signing.cer
```

## Smoke test after install

From the installed location:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\tools\Invoke-IronRdpSmokeTest.ps1 -InstallRoot $env:LOCALAPPDATA\Programs\IronRDP
```

This validates:

- `build-manifest.json` is present and parseable
- `ironrdp-client.exe --version` succeeds
- `ironrdp-client.exe --help` succeeds
- optional docs/FFI files are present when packaged
- installed MSIX layout when validating by package name

If you also provide connection credentials, the smoke helper can run a bounded
live session probe and return timing/log data instead of just launching the
client:

```pwsh
$credential = Get-Credential -UserName alice -Message 'RDP test credentials'
& .\tools\Invoke-IronRdpSmokeTest.ps1 `
  -InstallRoot $env:LOCALAPPDATA\Programs\IronRDP `
  -LaunchHost 10.0.0.20 `
  -Credential $credential `
  -ConnectSeconds 20
```

The helper forwards the secure credential through a redirected standard-input pipe.
It never adds the password to the IronRDP or PowerShell command line.

The live-connect result currently records:

- whether the client reached connection setup, image emission, and frame present
- client log path and tail
- frame counts
- copy/present timing summaries from the software render path
- reconnect and multitransport-abort counts

The current portable bundle has been validated on a clean Hyper-V
Windows Server 2025 guest using the same `Install-IronRdpPackage.ps1` and
`Invoke-IronRdpSmokeTest.ps1` flow documented here.

To launch the client without bounded validation:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\tools\Invoke-IronRdpSmokeTest.ps1 -InstallRoot $env:LOCALAPPDATA\Programs\IronRDP -LaunchHost 10.0.0.20 -Username alice
```

For an installed MSIX package:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\Invoke-IronRdpSmokeTest.ps1 -MsixPackageName DavidMartel.IronRDP
```

## Typical client usage

Direct TCP/TLS:

```pwsh
& "$env:LOCALAPPDATA\Programs\IronRDP\Start-IronRdpClient.ps1" 10.0.0.20 --username alice
```

The client prompts for the password without echoing it.

Help and version:

```pwsh
& "$env:LOCALAPPDATA\Programs\IronRDP\Start-IronRdpClient.ps1" --help
& "$env:LOCALAPPDATA\Programs\IronRDP\Start-IronRdpClient.ps1" --version
```

You can also run `ironrdp-client.exe` directly from the `client/` directory.

## Updating or replacing an install

Portable installs can be replaced by running the helper again against a newer
package with `-Force`:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\tools\Install-IronRdpPackage.ps1 -Force
```

Installer-based updates:

- `MSIX`: use the emitted `.appinstaller` when available for automatic
  upgrade checks, or reinstall the newer `.msix`
- `MSI`: install the newer `.msi`; the package is authored for major-upgrade
  replacement

## Hyper-V guest validation

This repo also ships a guest-side MSI smoke harness for the local Windows
Server Hyper-V test VM:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\tools\Invoke-HyperVInstallerTest.ps1 -MsiPath .\IronRDP.msi
```

The installer harness prompts for an existing guest account when `-TestCredential` is omitted.
It no longer creates an account from a password embedded in the offline bootstrap script.

The current baseline validated by this fork is:

- MSI install inside `WS2025-ReFS-Repair`
- `ironrdp-client --version`
- `ironrdp-client --help`
- `TermService`, `WinRM`, and `sshd` running
- guest IP discovery
- RDP port `3389` reachable from the host

There is now also a host-to-guest live session harness that keeps the guest
running and uses the packaged client to connect back into the VM:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\tools\Invoke-HyperVLiveConnectTest.ps1 -PackageRoot . -ConnectSeconds 25
```

The live-connect and e2e harnesses prompt with `Get-Credential` when `-Credential` is omitted.

The current observed Hyper-V baseline is:

- the running guest is reachable from the host over the Hyper-V Default Switch
  address (`172.23.x.x` in the current lab)
- the `dtm-net-switch` guest address (`10.10.20.250` in the current lab) is
  not yet host-reachable for RDP on this machine
- the native client reaches `session-rendering` status reliably against the VM
- the guest is currently sending software-compressed bitmap updates, including
  many `16`-bpp RLE bitmap streams, not EGFX/H.264
- advertising multitransport with `prefer-reliable` did not trigger a server
  UDP sideband request on this path
- the remaining dominant client-side render cost is the `softbuffer` backend
  conversion step, which currently measures around `~0.95-1.1 ms` per presented
  frame on this workstation

For richer diagnostics, the packaged toolset now includes a repeatable
Hyper-V e2e suite:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\tools\Invoke-HyperVE2ESuite.ps1 -PackageRoot . -ScenarioSet quick
```

Or through the repo build entrypoint:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\build.ps1 -Mode hyperv-suite -HyperVScenarioSet quick
```

The suite currently drives:

- a bounded baseline session
- resize and input automation against the live client window
- host clipboard mutation and CLIPRDR log capture
- guest-side control over WinRM using the reachable guest IP
- explicit capability reporting for clipboard, audio wiring, and unsupported device redirection
- explicit per-scenario health summaries with failures, warnings, staged clipboard/audio observations, workload-stage diagnosis, and workload launch mode reporting
- optional temporary host-side outage simulation by blocking outbound `3389`
- per-scenario screenshots, client logs, CPU samples, and JSON summaries

The current measured Hyper-V e2e baseline is:

- connection establishment is about `~130 ms`
- first image and first frame are about `~700 ms`
- the active guest path is still dominated by `Rdp61` plus `16`-bpp RLE bitmap updates
- the resize/reactivation path now completes cleanly without the earlier FastPath decompressor failure
- the native client no longer overwrites queued unpresented frames in the current resize workload after the pacing/coalescing pass
- resize scenarios now show client-handled clipboard activity, but guest-side text verification is still not proven end to end
- the guest-control path now enables and verifies WinRM, then stores reusable lab credentials in Windows Credential Manager under `IronRDP-HyperV-*`, `WSMAN/*`, and `TERMSRV/*`
- the default guest workload is now a direct WinRM-backed file write, so the suite no longer needs Notepad or session-`0` fallback just to prove guest-side activity
- suite summaries now report workload stage and launch mode explicitly; the currently validated baseline is `remote-file-write`, while a fully interactive in-session workload is still a follow-up item
- the suite now drives a deliberate guest-side audio pulse and can reach `playback-observed`, but it still needs a stronger interactive workload before app-driven audio assertions are deterministic
- device redirection remains explicitly unsupported on this branch because the client still uses `NoopRdpdrBackend`
- backend-local `softbuffer` conversion and present time are still the main client-side render bottlenecks, and the suite now breaks that path down far enough to separate surface acquisition cost from conversion/present cost

To deploy the portable bundle to another Windows machine over SSH without a local repo checkout, use:

```pwsh
pwsh -NoLogo -NoProfile -ExecutionPolicy Bypass -File .\scripts\windows\Deploy-IronRdpRemote.ps1 `
  -BundlePath T:\RustCache\artifacts\IronRDP\windows-server-only\bundles\IronRDP-DTM-WORK-0.0.0-dev-portable.zip `
  -RemoteHost dtm-p1gen7 `
  -SshKeyPath ~/.ssh/id_ed25519 `
  -UserKnownHostsFile ~/.ssh/ironrdp_known_hosts `
  -HostKeyAlias dtm-p1gen7 `
  -Force
```

Populate the dedicated known-hosts file only after verifying the server key
fingerprint through an independent trusted channel. The deployment script
ignores ambient SSH configuration, requires that pinned identity, uses only the
explicit private key, and disables ssh-agent, password authentication, and
forwarding before it transfers data or an optional smoke-test credential.

The [deployment script](../scripts/windows/Deploy-IronRdpRemote.ps1) uses
port 22 by default. If the SSH server listens elsewhere, pass its TCP port
explicitly, for example `-SshPort 2222`. Use a resolvable hostname or address
and keep the independently verified `-HostKeyAlias`. Use a distinct alias
when different ports on the same host represent different servers.

Add `-ValidateSshConfigurationOnly` to the command above to check the local
files, pin lookup and effective port before deployment. Inspect `sshPort`
in the result. This check uses `ssh -G` locally and opens no connection.
The same option list applies to the SCP transfer and all SSH commands.
The [offline policy tests](../scripts/windows/tests/Deploy-IronRdpRemote.Tests.ps1)
cover both port selection and invalid input.

## Uninstall

Portable uninstall:

```pwsh
Remove-Item "$env:LOCALAPPDATA\Programs\IronRDP" -Recurse -Force
```

MSI uninstall:

```pwsh
msiexec /x IronRDP.msi /qn
```

MSIX uninstall:

```pwsh
Remove-AppxPackage -Package (Get-AppxPackage -Name DavidMartel.IronRDP).PackageFullName
```
