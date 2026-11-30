# MachineGlass skins

The Brassworks skin is a layered 2170 × 725 PNG canvas. The original concept
image is retained as `brassworks-reference.png`; `brassworks-overlay.png` is
the runtime foreground texture. The overlay keeps the brass frame, plaques,
labels, lamps, header, and footer while alpha openings expose seven live
inserts. Runtime rendering order is optional background, live gauges and
readouts, then this foreground artwork.

`src/skin.rs` defines the named layout rectangles in normalized coordinates.
The module centers in source-image pixels are 204, 501, 798, 1096, 1393, 1690,
and 1987. Each gauge aperture maps to the ellipse around y=257; each lower
readout aperture maps to y=406..610. The seven slots are CPU, RAM, dedicated
GPU memory, shared GPU memory, overall GPU, Compute, and 3D. The status strip,
navigation selector, settings and pin hit targets, native window controls, and
drag area are described in the same skin definition.

To regenerate the overlay from the preserved reference image, run
`powershell -ExecutionPolicy Bypass -File scripts/Prepare-Brassworks-Overlay.ps1`.
The script clears the documented image apertures to alpha without modifying
the surrounding source pixels. Keep the reference and generated overlay in
sync when changing the cutout geometry.

The current app embeds the overlay PNG at compile time. A later skin can use
the same `SkinDefinition` shape with its own image, normalized slots, optional
background, and interaction regions; adding another skin selector entry is
the remaining wiring step for multiple assets.
