#!/bin/sh
# Convert the pinned manufacturer DAE and STL files without contacting ROS or the network.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
vendor=${1:?supply the pinned upstream Husky checkout}
test "$(git -C "$vendor" rev-parse HEAD)" = 41e15d283a8d955938204e79554a875264417bb9
test -z "$(git -C "$vendor" status --porcelain --untracked-files=no)"
assimp_bin=${ASSIMP_BIN:-/opt/homebrew/bin/assimp}
blender_bin=${BLENDER_BIN:-/Applications/Blender.app/Contents/MacOS/Blender}
result=${2:?supply a new conversion output directory}
mkdir -m 700 "$result"
result=$(CDPATH= cd -- "$result" && pwd)
mkdir "$result/work" "$result/visual"
meshes="$vendor/husky_description/meshes"
for source in base_link.dae top_chassis.dae top_plate.dae bumper.dae user_rail.dae wheel.dae accessories/300_mm_sensor_arch.dae; do
    name=${source##*/}
    "$assimp_bin" export "$meshes/$source" "$result/work/${name%.dae}.glb" -fglb2       >"$result/work/${name%.dae}.private.log" 2>&1
done
"$blender_bin" --background --factory-startup --python-exit-code 1 --python "$here/export_visuals.py" --   "$result" "$meshes/accessories/hokuyo_ust10.stl" >"$result/conversion.private.log" 2>&1
test -s "$result/visual/body.glb" && test -s "$result/visual/wheel.glb"
python3 - "$result/visual" <<'PY'
from pathlib import Path
import hashlib, json, struct, sys
root = Path(sys.argv[1])
summary = {}
for name in ("body.glb", "wheel.glb"):
    data = (root / name).read_bytes()
    magic, version, size, length, chunk = struct.unpack("<4sIII4s", data[:20])
    assert (magic, version, size, chunk) == (b"glTF", 2, len(data), b"JSON")
    doc = json.loads(data[20:20+length])
    assert len(doc["scenes"]) == 1 and doc.get("buffers") and len(data)<=4*1024*1024
    assert not any("uri" in item for key in ("buffers", "images") for item in doc.get(key, ()))
    assert not doc.get("extensionsUsed")
    summary[name] = {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                     "meshes": len(doc["meshes"]), "materials": len(doc["materials"])}
print(json.dumps(summary, sort_keys=True))
PY
