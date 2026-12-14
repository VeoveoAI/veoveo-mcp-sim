"""Assemble authentic Clearpath meshes in the axes of each measured URDF link."""
from array import array
import math
from pathlib import Path
import sys

import bpy
from mathutils import Matrix, Vector
from mathutils.bvhtree import BVHTree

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


def origin(xyz=(0, 0, 0), yaw=0.0):
    return Matrix.Translation(Vector(xyz)) @ Matrix.Rotation(yaw, 4, "Z")


def geometry(path, placement=None):
    if placement is None:
        placement = origin()
    previous = set(bpy.data.objects)
    if path.suffix == ".stl":
        bpy.ops.wm.stl_import(filepath=str(path))
    else:
        bpy.ops.import_scene.gltf(filepath=str(path))
    added = set(bpy.data.objects) - previous
    parts = sorted([obj for obj in added if obj.type == "MESH"], key=lambda obj: obj.name)
    if not parts:
        raise ValueError(f"manufacturer mesh has no geometry: {path.name}")
    bpy.context.view_layer.update()
    for mesh in parts:
        placed = placement @ mesh.matrix_world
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


def check_deck_mount(plate_parts, bracket_parts):
    # The pinned STL origin is the bracket's sole. Test the actual lowest
    # footprint against the deck triangles at those same horizontal points.
    plate = []
    top = max(vertex.co.z for part in plate_parts for vertex in part.data.vertices)
    for part in plate_parts:
        plate.append(BVHTree.FromPolygons(
            [vertex.co.copy() for vertex in part.data.vertices],
            [tuple(face.vertices) for face in part.data.polygons],
        ))
    supports = [vertex.co for part in bracket_parts for vertex in part.data.vertices]
    bottom = min(point.z for point in supports)
    foot = {(point.x, point.y) for point in supports if point.z - bottom <= 0.00025}
    if len(foot) < 3:
        raise ValueError("Hokuyo bracket has no measurable mounting footprint")
    gaps = []
    for x, y in sorted(foot):
        hits = [
            surface.ray_cast(Vector((x, y, top + 0.01)), Vector((0, 0, -1)))[0]
            for surface in plate
        ]
        heights = [hit.z for hit in hits if hit is not None]
        if not heights:
            raise ValueError("Hokuyo bracket footprint falls outside the top plate")
        gaps.append(bottom - max(heights))
    if max(map(abs, gaps)) > 0.0005:
        raise ValueError(f"Hokuyo bracket does not meet the deck: {min(gaps):.6f} to {max(gaps):.6f} m")
    return {"footSamples": len(gaps), "deckGapRangeM": [min(gaps), max(gaps)]}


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
# Default deck and front UST10 origins from the pinned decorations and
# Husky Xacros. The selected 300 mm arch has a separate fixed mount.
base_from_top_plate = origin((0.0812, 0, 0.245))
base_from_arch_mount = base_from_top_plate @ origin((0, 0, 0.300))
base_from_front_laser_mount = base_from_top_plate @ origin((0.2206, 0, 0.00635))
body = []
plate_parts = []
for name, placement, coating in [
    ("base_link", origin(), dark),
    ("top_chassis", origin(), yellow),
    ("top_plate", base_from_top_plate, deck),
    ("user_rail", origin((0.272, 0, 0.245)), rails),
    ("bumper", origin((0.48, 0, 0.091)), bumpers),
    ("bumper", origin((-0.48, 0, 0.091), math.pi), bumpers),
    ("300_mm_sensor_arch", base_from_arch_mount, arch),
]:
    parts = geometry(intermediate / (name + ".glb"), placement)
    if name == "top_plate":
        plate_parts = parts
    for part in parts:
        part.data.materials.append(coating)
        for face in part.data.polygons:
            face.material_index = 0
    body.extend(parts)
bracket_parts = geometry(sensor, base_from_front_laser_mount)
mount_check = check_deck_mount(plate_parts, bracket_parts)
for part in bracket_parts:
    part.data.materials.append(sensor_material)
    for face in part.data.polygons:
        face.material_index = 0
    body.append(part)
body_size = aabb(body)
if not (0.9 < body_size[0] < 1.25 and 0.5 < body_size[1] < 0.9 and 0.45 < body_size[2] < 1):
    raise ValueError(f"Husky body orientation or scale disagrees with the source: {body_size}")
export("body.glb", body)

# The flank texture gives the authored example subtle molded rings. It varies
# the rubber's base color only and has no light, shadow, lettering or logos.
FLANK_IMAGE_SIZE = 512
FLANK_UV_SPAN_M = 0.360
FLANK_RIBS_M = (0.105, 0.110, 0.115, 0.152, 0.157, 0.162)
FLANK_SRGB = (54, 58, 61)
FLANK_UV = "Wheel flank"


def wheel_flank_image():
    image = bpy.data.images.new("Husky rubber flank rings", width=FLANK_IMAGE_SIZE,
                                height=FLANK_IMAGE_SIZE, alpha=False, float_buffer=False)
    image.colorspace_settings.name = "sRGB"
    image.file_format = "PNG"
    pixels = array("f")
    for row in range(FLANK_IMAGE_SIZE):
        z = ((row + 0.5) / FLANK_IMAGE_SIZE - 0.5) * FLANK_UV_SPAN_M
        for column in range(FLANK_IMAGE_SIZE):
            x = ((column + 0.5) / FLANK_IMAGE_SIZE - 0.5) * FLANK_UV_SPAN_M
            radius = math.hypot(x, z)
            distance = min(abs(radius - rib) for rib in FLANK_RIBS_M)
            rib = 0.5 + 0.5 * math.cos(math.pi * min(distance / 0.0016, 1.0))
            pixels.extend((channel + 5 * rib) / 255 for channel in FLANK_SRGB)
            pixels.append(1.0)
    image.pixels.foreach_set(pixels)
    image.update()
    image.pack()
    return image


rubber = material("Tread rubber", (0.029, 0.036, 0.043), 0.0, 0.88)
sidewall = material("Sidewall rubber", (1.0, 1.0, 1.0), 0.0, 0.86)
inner_rubber = material("Shoulder and inner rubber", (0.046, 0.055, 0.063), 0.0, 0.74)
hub = material("Brushed hub", (0.24, 0.27, 0.3), 0.62, 0.44)
flank_texture = sidewall.node_tree.nodes.new("ShaderNodeTexImage")
flank_texture.image = wheel_flank_image()
flank_texture.interpolation = "Linear"
flank_texture.extension = "EXTEND"
flank_uv = sidewall.node_tree.nodes.new("ShaderNodeUVMap")
flank_uv.uv_map = FLANK_UV
sidewall.node_tree.links.new(flank_uv.outputs["UV"], flank_texture.inputs["Vector"])
flank_shader = next(node for node in sidewall.node_tree.nodes if node.type == "BSDF_PRINCIPLED")
sidewall.node_tree.links.new(flank_texture.outputs["Color"], flank_shader.inputs["Base Color"])

wheel = geometry(intermediate / "wheel.glb")
wheel_size = aabb(wheel)
if not (0.30 < wheel_size[0] < 0.37 and 0.10 < wheel_size[1] < 0.15 and 0.30 < wheel_size[2] < 0.37):
    raise ValueError(f"Husky wheel orientation or scale disagrees with the source: {wheel_size}")
axle_limits = [
    extreme(vertex.co.y for part in wheel for vertex in part.data.vertices)
    for extreme in (min, max)
]
flank_faces = [0, 0]
counts = [0, 0, 0, 0]
for part in wheel:
    for coating in (rubber, sidewall, hub, inner_rubber):
        part.data.materials.append(coating)
    # The local axle is Y. One continuous XZ projection maps both faces,
    # so splitting GLB primitives does not split the sidewall texture.
    uv = part.data.uv_layers.get(FLANK_UV) or part.data.uv_layers.new(name=FLANK_UV)
    part.data.uv_layers.active = uv
    for loop in part.data.loops:
        x, _, z = part.data.vertices[loop.vertex_index].co
        uv.data[loop.index].uv = (0.5 + x / FLANK_UV_SPAN_M, 0.5 + z / FLANK_UV_SPAN_M)
    for face in part.data.polygons:
        x, y, z = face.center
        side = int(y > 0)
        # Classify each axial flank by its measured outer plane and face normal.
        # A wide fan triangle still belongs to the flank when it spans the rim
        # radius threshold. The hub and tread around the flank keep their roles.
        axial_flank = (
            abs(face.normal.y) >= math.cos(math.radians(5))
            and abs(y - axle_limits[side]) <= 0.00035
            and any(math.hypot(part.data.vertices[v].co.x, part.data.vertices[v].co.z) >= 0.097
                    for v in face.vertices)
        )
        if axial_flank:
            index = 1
            flank_faces[side] += 1
        else:
            radius = math.hypot(x, z)
            index = 0 if radius >= 0.143 else 3 if radius >= 0.097 or abs(y) < 0.012 else 2
        face.material_index = index
        counts[index] += 1
if not all(counts[:3]) or not all(flank_faces):
    raise ValueError(f"Husky wheel regions are not separately represented: {counts}, flank faces: {flank_faces}")
export("wheel.glb", wheel)
print({"bodySizeM": body_size, "hokuyoMount": mount_check,
       "wheelSizeM": wheel_size, "wheelFaceMaterials": counts})
