# Battlemap Generator

A fast, modern battlemap editor and room-based random map generator for Windows,
inspired by grid-based floorplan tools. Planned stack: Rust + wgpu + egui.

Status: research. `research/` holds a reader for Floorplan Generator `.illf` files so
existing maps can be imported later. No map files or art are included in this repository;
the app will load assets from the user's own folders.

## Tools

`tools/district_export/` turns the campaign's battlemap pages (plots, blueprints, adventure sites)
into Battlemap Generator maps (`.bmap`): walls on square edges by building material, one level per
plane, elevation, and preview pictures:

```sh
python tools/district_export/export_district.py SRC_DIR PAGE OUT_DIR
```

See `tools/district_export/README.md` for the pages, the options and the texture names.
