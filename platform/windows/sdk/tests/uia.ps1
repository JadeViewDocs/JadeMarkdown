param([Parameter(Mandatory=$true)][string]$Smoke)
$ErrorActionPreference = 'Stop'

Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class JadeSdkProbe {
    [DllImport("user32.dll")]
    public static extern bool PostMessage(IntPtr hwnd, uint message, IntPtr w, IntPtr l);
}
'@

function Wait-For([scriptblock]$Probe, [string]$What) {
    for ($i = 0; $i -lt 160; $i++) {
        try {
            $found = & $Probe
            if ($found) { return $found }
        } catch {
            if ($_.Exception.GetBaseException() -isnot [Windows.Automation.ElementNotAvailableException]) {
                throw
            }
        }
        Start-Sleep -Milliseconds 35
    }
    throw "Timed out waiting for $What"
}

$start = [Diagnostics.ProcessStartInfo]::new()
$start.FileName = (Resolve-Path -LiteralPath $Smoke).Path
$start.Arguments = '--uia'
$start.UseShellExecute = $false
$start.RedirectStandardOutput = $true
$start.CreateNoWindow = $true
$process = [Diagnostics.Process]::Start($start)
$parent = [IntPtr]::Zero
try {
    $ready = $process.StandardOutput.ReadLineAsync()
    if (!$ready.Wait(5000) -or !$ready.Result) { throw 'C UIA host did not start' }
    $handles = $ready.Result.Trim() -split '\s+'
    if ($handles.Count -ne 2) { throw "Bad host handles: $($ready.Result)" }
    $parent = [IntPtr]::new([Convert]::ToInt64($handles[0], 16))
    $child = [IntPtr]::new([Convert]::ToInt64($handles[1], 16))
    $root = [Windows.Automation.AutomationElement]::FromHandle($child)
    $type = [Windows.Automation.PropertyCondition]::new(
        [Windows.Automation.AutomationElement]::ControlTypeProperty,
        [Windows.Automation.ControlType]::Document
    )
    $document = Wait-For {
        $root.FindFirst([Windows.Automation.TreeScope]::Descendants, $type)
    } 'native Document child'
    $text = Wait-For {
        $pattern = $null
        if ($document.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern, [ref]$pattern)) { $pattern }
    } 'native TextPattern'
    $range = $text.DocumentRange
    $whole = $range.GetText(-1)
    foreach ($expected in @('SDK UIA heading', 'SDK task off', 'SDK task on', 'SDK paragraph 96', 'SDK-UIA-END')) {
        if (!$whole.Contains($expected)) { throw "Native full range missed $expected" }
    }
    $tasks = @($range.GetChildren() | Where-Object { $_.Current.ControlType -eq [Windows.Automation.ControlType]::CheckBox })
    if ($tasks.Count -ne 2) { throw "Expected 2 embedded check boxes; got $($tasks.Count)" }
    $toggle = @($tasks | ForEach-Object { $_.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Current.ToggleState.ToString() })
    if (($toggle -join ',') -ne 'Off,On') { throw "Wrong system checkbox states: $toggle" }
    $marker = 'SDK-UIA-END'
    $end = $range.Clone()
    $end.MoveEndpointByRange([Windows.Automation.Text.TextPatternRangeEndpoint]::Start,
                             $end, [Windows.Automation.Text.TextPatternRangeEndpoint]::End)
    $moved = $end.MoveEndpointByUnit([Windows.Automation.Text.TextPatternRangeEndpoint]::Start,
                                     [Windows.Automation.Text.TextUnit]::Paragraph, -1)
    if ($moved -ne -1 -or $end.GetText(-1).Trim() -ne $marker) { throw 'Native paragraph navigation did not reach the tail' }
    $visible = ($text.GetVisibleRanges() | ForEach-Object { $_.GetText(-1) }) -join ''
    if ($visible.Contains($marker)) { throw 'Native visibility exposed an offscreen tail' }
    $end.ScrollIntoView($true)
    [void](Wait-For {
        $visible = ($text.GetVisibleRanges() | ForEach-Object { $_.GetText(-1) }) -join ''
        if ($visible.Contains($marker)) { $true }
    } 'tail after native ScrollIntoView')
    $end.Select()
    [void](Wait-For {
        if (($text.GetSelection() | ForEach-Object { $_.GetText(-1) }) -contains $marker) { $true }
    } 'tail after native Select')
    if ($range.GetText(-1) -ne $whole) { throw 'Cached native range changed across scroll' }
    Write-Output 'Windows C SDK UIA: full native document, embedded Off/On tasks, scroll, select, cached range OK'
} finally {
    if ($parent -ne [IntPtr]::Zero) {
        [void][JadeSdkProbe]::PostMessage($parent, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
    }
    if (!$process.WaitForExit(5000)) { $process.Kill() }
    $process.Dispose()
}
