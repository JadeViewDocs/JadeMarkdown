# Generate the small PNG and JPEG fixtures for the Windows reader demo.
Add-Type -AssemblyName System.Drawing
$out = Join-Path $PSScriptRoot 'media'
New-Item -ItemType Directory -Path $out -Force | Out-Null

$png = [Drawing.Bitmap]::new(252,74,[Drawing.Imaging.PixelFormat]::Format32bppArgb)
$g = [Drawing.Graphics]::FromImage($png)
$g.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::AntiAlias
$g.Clear([Drawing.Color]::Transparent)
foreach ($shape in @(@(19,185,51,184,220),@(79,215,84,218,172),@(139,255,254,171,92))) {
    $b = [Drawing.SolidBrush]::new([Drawing.Color]::FromArgb($shape[1],$shape[2],$shape[3],$shape[4]))
    $g.FillEllipse($b,$shape[0],10,90,54)
    $b.Dispose()
}
$png.Save((Join-Path $out 'alpha.png'),[Drawing.Imaging.ImageFormat]::Png)
$g.Dispose()
$png.Dispose()

$jpg = [Drawing.Bitmap]::new(252,74)
$g = [Drawing.Graphics]::FromImage($jpg)
$g.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::AntiAlias
for ($y=0; $y -lt 74; $y++) {
    $pen=[Drawing.Pen]::new([Drawing.Color]::FromArgb(28+2*$y,72+$y,142+$y))
    $g.DrawLine($pen,0,$y,251,$y)
    $pen.Dispose()
}
$g.FillEllipse([Drawing.Brushes]::Wheat,182,9,29,29)
[Drawing.Point[]]$mountains=@([Drawing.Point]::new(0,74),[Drawing.Point]::new(61,20),[Drawing.Point]::new(108,61),[Drawing.Point]::new(157,30),[Drawing.Point]::new(231,74))
$g.FillPolygon([Drawing.Brushes]::MidnightBlue,$mountains)
$jpg.Save((Join-Path $out 'landscape.jpg'),[Drawing.Imaging.ImageFormat]::Jpeg)
$g.Dispose()
$jpg.Dispose()
