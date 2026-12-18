# Run each Cargo resolution separately so JS features never leak into yards-rust.
param([switch]$Test)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$manifest = Join-Path $PSScriptRoot 'Cargo.toml'
$evidence = Join-Path $root 'target/desktop-comparison/build'
New-Item -ItemType Directory -Force -Path $evidence | Out-Null
Push-Location $root
try {
    foreach ($driver in 'rust','js') {
        $package = "yards-$driver"
        $common = @('--manifest-path', $manifest, '--locked', '-p', $package)
        $tree = cargo tree @common -e normal --prefix none --format '{p} [{f}]'
        if ($LASTEXITCODE) { throw "Cannot inspect $package" }
        $tree | Set-Content -Encoding utf8 -Path (Join-Path $evidence "$package.txt")
        $hasScript = [bool]($tree -match '^rwg-script v')
        $hasQuickJS = [bool]($tree -match '^rwg-rquickjs-sys v')
        if (($hasScript -ne ($driver -eq 'js')) -or ($hasQuickJS -ne ($driver -eq 'js'))) {
            throw "Unexpected script dependencies for $package"
        }
        if ($Test) {
            cargo test @common --target-dir target
            if ($LASTEXITCODE) { throw "Failed tests for $package" }
            cargo test @common --target-dir target -- --ignored render_snapshot
            if ($LASTEXITCODE) { throw "Failed snapshots for $package" }
        }
        cargo build @common --release --target-dir target
        if ($LASTEXITCODE) { throw "Failed build for $package" }
        Get-FileHash -LiteralPath "target/release/$package.exe"
    }
    if ($Test) {
        foreach ($theme in 'light','dark') {
            $rust = Get-FileHash -LiteralPath "target/shots/yards-rust-$theme.png"
            $js = Get-FileHash -LiteralPath "target/shots/yards-js-$theme.png"
            if ($rust.Hash -ne $js.Hash) { throw "Different $theme snapshots" }
            Write-Output "Matching $theme snapshots"
        }
    }
} finally {
    Pop-Location
}
