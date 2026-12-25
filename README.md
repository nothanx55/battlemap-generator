# Battlemap Generator

A fast, modern battlemap editor and room-based random map generator for Windows,
inspired by grid-based floorplan tools. Planned stack: Rust + wgpu + egui.

Status: research. `research/` holds a reader for Floorplan Generator `.illf` files so
existing maps can be imported later. No map files or art are included in this repository;
the app will load assets from the user's own folders.

## Tools

`tools/district_export/` turns the district battlemap pages (plots and blueprints) into wall-only
Floorplan Generator maps (`.illf`, one plane per level) and Battlemap Generator maps (`.bmap`):

```sh
python tools/district_export/export_district.py SRC_DIR PAGE OUT_DIR --template blank.illf
```

See `tools/district_export/README.md` for the options and the parts of the `.illf` format that are still uncertain.
