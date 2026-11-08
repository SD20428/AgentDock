# G9: silent per-user NSIS install -> checks -> run the installed app -> silent uninstall -> checks.
# Test data is isolated (AGENTDOCK_DATA_DIR); nothing of the user's own AgentDock data is touched.
$ErrorActionPreference = "Continue"
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$env:Path = [Environment]::GetEnvironmentVariable("Path","Machine") + ";" + [Environment]::GetEnvironmentVariable("Path","User")
$W = Join-Path $env:USERPROFILE "AgentDockE2E"
$setup = Get-ChildItem "$W\inst" -Recurse -Filter "*setup.exe" | Select-Object -First 1

function Check($name, $ok, $detail = "") { "{0}  {1}{2}" -f $(if ($ok) {"PASS"} else {"FAIL"}), $name, $(if ($detail) {"  - $detail"} else {""}) }
function Entry { Get-ChildItem "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall" -EA SilentlyContinue | Get-ItemProperty | Where-Object { $_.DisplayName -like "AgentDock*" } }
$lnks = @("$env:APPDATA\Microsoft\Windows\Start Menu\Programs\AgentDock.lnk", "$env:USERPROFILE\Desktop\AgentDock.lnk")

"setup: $($setup.Name) ($([math]::Round($setup.Length/1MB,1)) MB)"

$free0 = (Get-PSDrive C).Free

# ---- install ----
$p = Start-Process -FilePath $setup.FullName -ArgumentList "/S" -Wait -PassThru
Check "silent install exit 0" ($p.ExitCode -eq 0) "exit=$($p.ExitCode)"
$e = Entry
Check "uninstall registry entry (HKCU, per-user)" ($null -ne $e) "$($e.DisplayName) $($e.DisplayVersion)"
$dir = if ($e.InstallLocation) { $e.InstallLocation.Trim('"') } else { "$env:LOCALAPPDATA\AgentDock" }
$exe = Join-Path $dir "agentdock.exe"
Check "program installed" (Test-Path $exe) $exe
Check "uninstaller present" (Test-Path (Join-Path $dir "uninstall.exe"))
Check "start menu shortcut" (Test-Path $lnks[0]) $lnks[0]
"desktop shortcut: $(Test-Path $lnks[1])"
"install size: {0:N1} MB" -f ((Get-ChildItem $dir -Recurse -File | Measure-Object Length -Sum).Sum/1MB)

# ---- run the installed app ----
$env:AGENTDOCK_DATA_DIR = "$W\data-install"; $env:AGENTDOCK_CLAUDE_SETTINGS = "$W\claude-settings.json"
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9333"
$g = Start-Process -FilePath $exe -PassThru
$smoke = node "$W\repo\scripts\install-smoke.mjs"
"smoke: $smoke"
$sm = $smoke | ConvertFrom-Json
Check "installed app: GUI renders, supervisor connected, session runs" $sm.ok
$sup = Get-CimInstance Win32_Process | Where-Object { $_.Name -eq "agentdock.exe" -and $_.CommandLine -like "*--supervisor*" -and $_.CommandLine -like "*data-install*" }
Check "supervisor runs from the installed path" ($sup.ExecutablePath -eq $exe) "$($sup.ExecutablePath)"
Stop-Process -Id $g.Id -Force -EA SilentlyContinue
$sup | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -EA SilentlyContinue }
Start-Sleep -Seconds 2
Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS

# ---- uninstall ----
$u = Start-Process -FilePath (Join-Path $dir "uninstall.exe") -ArgumentList "/S" -Wait -PassThru
# The NSIS uninstaller re-launches itself from %TEMP%; wait until the files are gone.
$t0 = Get-Date
while ((Test-Path $exe) -and ((Get-Date) - $t0).TotalSeconds -lt 60) { Start-Sleep -Milliseconds 500 }
Start-Sleep -Seconds 2
Check "silent uninstall exit 0" ($u.ExitCode -eq 0) "exit=$($u.ExitCode)"
Check "program files removed" (-not (Test-Path $exe)) "dir exists: $(Test-Path $dir)"
Check "registry entry removed" ($null -eq (Entry))
Check "start menu shortcut removed" (-not (Test-Path $lnks[0]))
Check "user data kept (isolated data dir)" (Test-Path "$W\data-install\agentdock.db")
"WebView2 profile (%LOCALAPPDATA%\dev.agentdock.app) exists after uninstall: $(Test-Path "$env:LOCALAPPDATA\dev.agentdock.app")"
"agentdock processes left: $(@(Get-Process agentdock -EA SilentlyContinue).Count)"
"C: free change: {0:N1} MB" -f (((Get-PSDrive C).Free - $free0)/1MB)
