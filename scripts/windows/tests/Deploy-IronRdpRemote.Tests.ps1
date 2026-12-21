Describe 'Deploy-IronRdpRemote SSH policy' {
    BeforeAll {
        $scriptPath = Join-Path $PSScriptRoot '..\Deploy-IronRdpRemote.ps1'
        $bundlePath = Join-Path $TestDrive 'bundle.zip'
        $keyPath = Join-Path $TestDrive 'id_ed25519'
        $knownHostsPath = Join-Path $TestDrive 'known_hosts'

        Set-Content -LiteralPath $bundlePath -Value 'validation-only placeholder'
        & ssh-keygen -q -t ed25519 -N '' -f $keyPath
        if ($LASTEXITCODE -ne 0) {
            throw 'failed to create an ephemeral SSH key for the test'
        }

        $publicKey = (Get-Content -LiteralPath "$keyPath.pub" -Raw).Trim().Split(' ')
        Set-Content -LiteralPath $knownHostsPath -Value "ironrdp-test $($publicKey[0]) $($publicKey[1])"
    }

    # Protects: SSH, SCP and smoke-test transport share the selected port even with -F none.
    # Detects: Ignoring the override or changing the default can send a deployment to the wrong listener.
    # Needs: OpenSSH ssh -G, ssh-keygen and temporary fixtures only. No network connection.
    # Breadcrumb: scripts/windows/Deploy-IronRdpRemote.ps1 (Build-SshArgs, Assert-SshSecurityPolicy).
    It 'validates the effective deployment port for <case>' -ForEach @(
        @{ case = 'an omitted port'; options = @{}; expected = 22 }
        @{ case = 'a nonstandard listener'; options = @{ SshPort = 2222 }; expected = 2222 }
    ) {
        $result = & $scriptPath @options `
            -BundlePath $bundlePath `
            -RemoteHost 'example.invalid' `
            -RemoteUser 'ironrdp-test' `
            -SshKeyPath $keyPath `
            -UserKnownHostsFile $knownHostsPath `
            -HostKeyAlias 'ironrdp-test' `
            -ValidateSshConfigurationOnly

        $result.validated | Should -BeTrue
        $result.sshPort | Should -Be $expected
    }

    # Protects: Only valid TCP ports reach the deployment helpers.
    # Detects: Accidentally accepting zero or a port beyond the TCP range.
    # Needs: Pester and the temporary fixtures above. Parameter validation must fail before SSH.
    # Breadcrumb: scripts/windows/Deploy-IronRdpRemote.ps1 (SshPort).
    It 'rejects invalid SSH port <port>' -ForEach @(@{ port = 0 }, @{ port = 65536 }) {
        {
            & $scriptPath `
                -BundlePath $bundlePath `
                -RemoteHost 'example.invalid' `
                -RemoteUser 'ironrdp-test' `
                -SshKeyPath $keyPath `
                -UserKnownHostsFile $knownHostsPath `
                -HostKeyAlias 'ironrdp-test' `
                -SshPort $port `
                -ValidateSshConfigurationOnly
        } | Should -Throw -ErrorId 'ParameterArgumentValidationError*'
    }

    It 'validates a pinned host with explicit key-only authentication' {
        $result = & $scriptPath `
            -BundlePath $bundlePath `
            -RemoteHost 'example.invalid' `
            -RemoteUser 'ironrdp-test' `
            -SshKeyPath $keyPath `
            -UserKnownHostsFile $knownHostsPath `
            -HostKeyAlias 'ironrdp-test' `
            -ValidateSshConfigurationOnly

        $result.validated | Should -BeTrue
        $result.hostKeyAlias | Should -Be 'ironrdp-test'
        $result.sshKeyPath | Should -Be (Resolve-Path -LiteralPath $keyPath).Path
        $result.userKnownHostsFile | Should -Be (Resolve-Path -LiteralPath $knownHostsPath).Path
    }

    It 'fails closed when the pinned alias is absent' {
        {
            & $scriptPath `
                -BundlePath $bundlePath `
                -RemoteHost 'example.invalid' `
                -RemoteUser 'ironrdp-test' `
                -SshKeyPath $keyPath `
                -UserKnownHostsFile $knownHostsPath `
                -HostKeyAlias 'unexpected-host' `
                -ValidateSshConfigurationOnly
        } | Should -Throw "no pinned host key for 'unexpected-host'*"
    }

    It 'rejects an option-like SSH username' {
        {
            & $scriptPath `
                -BundlePath $bundlePath `
                -RemoteHost 'example.invalid' `
                -RemoteUser '-oProxyCommand=unexpected' `
                -SshKeyPath $keyPath `
                -UserKnownHostsFile $knownHostsPath `
                -HostKeyAlias 'ironrdp-test' `
                -ValidateSshConfigurationOnly
        } | Should -Throw 'RemoteUser contains unsupported characters*'
    }
}
