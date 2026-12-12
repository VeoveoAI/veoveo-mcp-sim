"""Assemble authentic Clearpath meshes in the axes of each measured URDF link."""
import math
from pathlib import Path
import sys

import bpy
from mathutils import Matrix, Vector

result, sensor = map(Path, sys.argv[sys.argv.index("--") + 1:])
intermediate = result / "work"
visuals = result / "visual"


def material(name, rgb, metallic=0.0, roughness=0.65):
    item = bpy.data.materials.new(name)
    item.use_nodes = True
    shader = next(node for node in item.node_tree.nodes if node.type == "BSDF_PRINCIPLED")
    shader.inputs["Base Color"].default_value = (*rgb, 1.0)
    shader.inputs["Metallic"].default_value = metallic
    shader.inputs["Roughness"].default_value = roughness
    return item


def geometry(path, offset=(0, 0, 0), yaw=0.0):
    previous = set(bpy.data.objects)
    if path.suffix == ".stl":
        bpy.ops.wm.stl_import(filepath=str(path))
    else:
        bpy.ops.import_scene.gltf(filepath=str(path))
    added = set(bpy.data.objects) - previous
    rigid = Matrix.Translation(Vector(offset)) @ Matrix.Rotation(yaw, 4, "Z")
    parts = sorted([obj for obj in added if obj.type == "MESH"], key=lambda obj: obj.name)
    if not parts:
        raise ValueError(f"manufacturer mesh has no geometry: {path.name}")
    bpy.context.view_layer.update()
    for mesh in parts:
        placed = rigid @ mesh.matrix_world
        mesh.data = mesh.data.copy()
        mesh.parent = None
        mesh.matrix_world = Matrix.Identity(4)
        mesh.data.transform(placed)
        mesh.data.materials.clear()
    for obj in added - set(parts):
        bpy.data.objects.remove(obj, do_unlink=True)
    return parts


def aabb(parts):
    points = [tuple(vertex.co) for part in parts for vertex in part.data.vertices]
    minimum = [min(p[axis] for p in points) for axis in range(3)]
    maximum = [max(p[axis] for p in points) for axis in range(3)]
    return [max_v-min_v for min_v,max_v in zip(minimum, maximum)]


def export(name, parts):
    bpy.ops.object.select_all(action="DESELECT")
    for mesh in parts:
        mesh.select_set(True)
    # The glTF instance is attached beneath a measured URDF link. It uses the
    # manufacturer's numerical axes exactly, with no scene-level up-axis change.
    bpy.ops.export_scene.gltf(filepath=str(visuals / name), use_selection=True,
                             export_yup=False, export_animations=False)
    for mesh in parts:
        bpy.data.objects.remove(mesh, do_unlink=True)


bpy.ops.object.select_all(action="SELECT")
bpy.ops.object.delete()
yellow = material("Husky yellow painted metal", (0.83, 0.51, 0.035), 0.18, 0.43)
dark = material("Charcoal powder-coated frame", (0.065, 0.078, 0.087), 0.35)
deck = material("Machined charcoal deck", (0.11, 0.13, 0.144), 0.55, 0.5)
rails = material("Dark anodized mounting rails", (0.09, 0.112, 0.129), 0.58, 0.44)
bumpers = material("Black rubber bumpers", (0.027, 0.035, 0.042))
arch = material("Anodized sensor arch", (0.24, 0.28, 0.32), 0.65, 0.44)
sensor_material = material("Hokuyo dark sensor housing", (0.033, 0.041, 0.047), 0.25, 0.38)
body = []
for name, offset, yaw, coating in [
    ("base_link", (0, 0, 0), 0, dark),
    ("top_chassis", (0, 0, 0), 0, yellow),
    ("top_plate", (0.0812, 0, 0.245), 0, deck),
    ("user_rail", (0.272, 0, 0.245), 0, rails),
    ("bumper", (0.48, 0, 0.091), 0, bumpers),
    ("bumper", (-0.48, 0, 0.091), math.pi, bumpers),
    ("300_mm_sensor_arch", (0.0812, 0, 0.545), 0, arch),
]:
    parts = geometry(intermediate / (name + ".glb"), offset, yaw)
    for part in parts:
        part.data.materials.append(coating)
        for face in part.data.polygons:
            face.material_index = 0
    body.extend(parts)
for part in geometry(sensor, (0.3018, 0, 0.55135)):
    part.data.materials.append(sensor_material)
    for face in part.data.polygons:
        face.material_index = 0
    body.append(part)
body_size = aabb(body)
if not (0.9 < body_size[0] < 1.25 and 0.5 < body_size[1] < 0.9 and 0.45 < body_size[2] < 1):
    raise ValueError(f"Husky body orientation or scale disagrees with the source: {body_size}")
export("body.glb", body)

rubber = material("Tread rubber", (0.029, 0.036, 0.043), 0.0, 0.88)
sidewall = material("Sidewall rubber", (0.046, 0.055, 0.063), 0.0, 0.74)
hub = material("Brushed hub", (0.24, 0.27, 0.3), 0.62, 0.44)
wheel = geometry(intermediate / "wheel.glb")
wheel_size = aabb(wheel)
if not (0.30 < wheel_size[0] < 0.37 and 0.10 < wheel_size[1] < 0.15 and 0.30 < wheel_size[2] < 0.37):
    raise ValueError(f"Husky wheel orientation or scale disagrees with the source: {wheel_size}")
counts = [0, 0, 0]
for part in wheel:
    for coating in (rubber, sidewall, hub):
        part.data.materials.append(coating)
    for face in part.data.polygons:
        # Keep the exact authored tread and shape. Distinguish wheel regions by
        # measured radius around the manufacturer's lateral Y axle.
        x, y, z = face.center
        radius = math.hypot(x, z)
        index = 0 if radius >= 0.143 else 1 if radius >= 0.097 else 2
        if index >= 2 and abs(y) < 0.012:
            index = 1
        face.material_index = index
        counts[index] += 1
if not all(counts):
    raise ValueError(f"Husky wheel regions are not separately represented: {counts}")
export("wheel.glb", wheel)
print({"bodySizeM": body_size, "wheelSizeM": wheel_size, "wheelFaceMaterials": counts})
