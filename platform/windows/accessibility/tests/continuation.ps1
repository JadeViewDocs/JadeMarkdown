
param(
    [Parameter(Mandatory=$true)]
    [string]$Reader
)
$ErrorActionPreference = 'Stop'

Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class JadeProbeWindow {
  private delegate bool EnumProc(IntPtr handle, IntPtr param);
  [DllImport("user32.dll")] private static extern bool EnumWindows(EnumProc f, IntPtr arg);
  [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint id);
  [DllImport("user32.dll")] private static extern int GetWindowTextLength(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hWnd, uint id, IntPtr w, IntPtr l);
  public static IntPtr Find(int process) {
    IntPtr result = IntPtr.Zero;
    EnumWindows(delegate(IntPtr window, IntPtr slot) {
      uint owner;
      GetWindowThreadProcessId(window, out owner);
      if (owner == (uint)process && GetWindowTextLength(window) > 0) {
        result = window;
        return false;
      }
      return true;
    }, IntPtr.Zero);
    return result;
  }
}
'@

function Wait-For([scriptblock]$Probe, [string]$What) {
    for ($i = 0; $i -lt 160; $i++) {
        $found = & $Probe
        if ($found) { return $found }
        Start-Sleep -Milliseconds 35
    }
    throw "Timed out waiting for $What"
}

$script:transientVisibleQueries = 0
function Read-Visible($pattern) {
    try { return ($pattern.GetVisibleRanges() | ForEach-Object { $_.GetText(-1) }) -join '' }
    catch {
        if ($_.Exception.GetBaseException() -is [Windows.Automation.ElementNotAvailableException]) {
            $script:transientVisibleQueries++
            return ''
        }
        throw
    }
}

$work = Join-Path ([IO.Path]::GetTempPath()) ("jade-uia-continuation-" + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($work)
$md = Join-Path $work 'continuation.md'
$lineCount = 118
$lines = 1..$lineCount | ForEach-Object { 'CONTINUATION-LINE-{0:D3}' -f $_ }
$lines += 'WINDOWS-CONTINUATION-END'
[IO.File]::WriteAllText($md, ($lines -join "`n`n"), [Text.UTF8Encoding]::new($false))
$start = [Diagnostics.ProcessStartInfo]::new()
$start.FileName = (Resolve-Path -LiteralPath $Reader).Path
$start.Arguments = '"' + $md + '"'
$start.UseShellExecute = $false
$start.CreateNoWindow = $true
$start.EnvironmentVariables['JADE_READER_TEST_WINDOW_HIDDEN'] = '1'
$start.EnvironmentVariables['JADE_READER_TEST_WINDOW_UIA'] = '1'
$start.EnvironmentVariables['JADE_READER_TRACE_FILE'] = (Join-Path $work 'reader.log')
$process = [Diagnostics.Process]::Start($start)
$hwnd = [IntPtr]::Zero
try {
    $hwnd = Wait-For {
        $found = [JadeProbeWindow]::Find($process.Id)
        if ($found -ne [IntPtr]::Zero) { $found }
    } 'hidden Reader hwnd'
    if ([JadeProbeWindow]::IsWindowVisible($hwnd)) { throw 'Probe must not show a window.' }

    $root = [Windows.Automation.AutomationElement]::FromHandle($hwnd)
    $type = [Windows.Automation.PropertyCondition]::new(
        [Windows.Automation.AutomationElement]::ControlTypeProperty,
        [Windows.Automation.ControlType]::Document
    )
    $document = Wait-For {
        $root.FindFirst([Windows.Automation.TreeScope]::Descendants, $type)
    } 'Reader Document'
    $text = Wait-For {
        $p = $null
        if ($document.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern, [ref]$p) -and
            (Read-Visible $p).Contains($lines[0])) { $p }
    } 'first visible native text'
    $scroll = Wait-For {
        $p = $null
        if ($document.TryGetCurrentPattern([Windows.Automation.ScrollPattern]::Pattern, [ref]$p)) { $p }
    } 'native scroll pattern'
    if ((Read-Visible $text).Contains($lines[-1])) { throw 'Fixture did not span multiple viewports.' }

    $startPoint = [Windows.Automation.Text.TextPatternRangeEndpoint]::Start
    $endPoint = [Windows.Automation.Text.TextPatternRangeEndpoint]::End
    $paragraph = [Windows.Automation.Text.TextUnit]::Paragraph
    $cached = $text.DocumentRange
    $whole = $cached.GetText(-1)
    $sourceLines = @($whole -split '\r?\n' | Where-Object { $_ })
    if (($sourceLines -join '|') -ne ($lines -join '|')) {
        throw "Initial native DocumentRange did not contain the complete source in order: $($sourceLines.Count) paragraphs"
    }
    if ($cached.GetText(1) -ne 'C') { throw 'Native text length bound was not honored.' }
    $range = $cached.Clone()
    $range.ExpandToEnclosingUnit($paragraph)
    $scrolls = 0
    $current = ''
    for ($i = 0; $i -lt $lines.Count; $i++) {
        $current = $range.GetText(-1).Trim()
        if ($current -ne $lines[$i]) {
            throw "Expected $($lines[$i]) at index $i, got '$current'"
        }
        $visible = $text.GetVisibleRanges()
        if ($range.CompareEndpoints($startPoint, $visible[-1], $endPoint) -ge 0) {
            $range.ScrollIntoView($true)
            $expected = $lines[$i]
            [void](Wait-For { if ((Read-Visible $text).Contains($expected)) { $true } } "range $expected")
            if ($range.GetText(-1).Trim() -ne $expected) { throw 'Source range changed after scroll.' }
            $scrolls++
        }
        if ($i -lt $lines.Count - 1 -and $range.Move($paragraph, 1) -ne 1) {
            throw "Native TextPattern stopped after $current"
        }
    }

    if ($scrolls -lt 3) { throw "Need multiple real scrolling transitions; got $scrolls." }
    if ($cached.GetText(-1) -ne $whole) { throw 'Cached document source changed across repaints.' }
    $range.Select()
    $expected = $lines[-1]
    [void](Wait-For {
        try {
            $selected = ($text.GetSelection() | ForEach-Object { $_.GetText(-1) }) -join ''
            if ($selected.Trim() -eq $expected) { $true }
        } catch {
            if ($_.Exception.GetBaseException() -isnot [Windows.Automation.ElementNotAvailableException]) { throw }
        }
    } 'native selection of the end marker')
    [PSCustomObject]@{
        Paragraphs = $lines.Count
        CachedInitialFullRange = $true
        RetainedAcrossRepaints = $true
        SelectedEnd = $true
        WindowsScrollIntoView = $scrolls
        End = $current
        ScrollPercent = $scroll.Current.VerticalScrollPercent
        Hidden = (-not [JadeProbeWindow]::IsWindowVisible($hwnd))
        TransientVisibleQueries = $script:transientVisibleQueries
    } | ConvertTo-Json -Compress
}
finally {
    if ($hwnd -ne [IntPtr]::Zero -and (-not $process.HasExited)) {
        [void][JadeProbeWindow]::PostMessage($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
    }
    if (-not $process.WaitForExit(3500)) { $process.Kill() }
    $process.Dispose()
}
