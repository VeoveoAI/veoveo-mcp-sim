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


def deck_hardware(plate_parts, obstacles):
    # Metres in base_link, with the top plane measured from the pinned plate.
    # Each finish shares one mesh, including the repeated holes and fasteners.
    coatings = [
        material("Service cover flange", (0.14, 0.16, 0.175), 0.47, 0.47),
        material("Service cover satin graphite", (0.065, 0.087, 0.099), 0.30, 0.52),
        material("Traction pad matte graphite", (0.026, 0.038, 0.044), 0.0, 0.81),
        material("Traction pad raised ribs", (0.061, 0.079, 0.085), 0.0, 0.69),
        material("Mounting strip anodized alloy", (0.19, 0.225, 0.242), 0.46, 0.44),
        material("Mounting bore interior", (0.048, 0.060, 0.067), 0.25, 0.67),
        material("Satin steel fasteners", (0.34, 0.40, 0.43), 0.60, 0.43),
        material("Amber equipment edge inserts", (0.62, 0.28, 0.034), 0.08, 0.51),
    ]
    flange, cover, pad, rib, strip, bore, steel, amber = range(len(coatings))
    top = max(vertex.co.z for part in plate_parts for vertex in part.data.vertices)
    vertices, faces, finishes, footprints = [], [], [], []

    def extent(points):
        return tuple((min(axis), max(axis)) for axis in zip(*points))

    def reserve(points, low, high):
        footprint = extent(points)
        footprints.append((*footprint, (top+low, top+high)))

    def loop(points, height):
        indices = tuple(range(len(vertices), len(vertices) + len(points)))
        vertices.extend((x, y, top + height) for x, y in points)
        return indices

    def face(indices, finish):
        faces.append(indices)
        finishes.append(finish)

    def wall(lower, upper, finish):
        for i in range(len(lower)):
            j = (i + 1) % len(lower)
            face((lower[i], lower[j], upper[j], upper[i]), finish)

    def solid(bottom, middle, crown, heights, finish):
        reserve(bottom, heights[0], heights[2])
        low, rim, high = (loop(points, height) for points, height in zip((bottom, middle, crown), heights))
        face(low[::-1], finish)
        wall(low, rim, finish)
        wall(rim, high, finish)
        face(high, finish)

    def corners(x, y, u, v, chamfer):
        return [(x+u, y-v+chamfer), (x+u, y+v-chamfer), (x+u-chamfer, y+v),
                (x-u+chamfer, y+v), (x-u, y+v-chamfer), (x-u, y-v+chamfer),
                (x-u+chamfer, y-v), (x+u-chamfer, y-v)]

    def plate(x, y, u, v, chamfer, base, height, bevel, finish):
        footprint = corners(x, y, u, v, chamfer)
        crown = corners(x, y, u-bevel, v-bevel, chamfer)
        solid(footprint, footprint, crown, (base, height-bevel, height), finish)

    def ring(x, y, radius, sides):
        return [(x+radius*math.cos(math.tau*i/sides), y+radius*math.sin(math.tau*i/sides))
                for i in range(sides)]

    def fastener(x, y, base):
        # A compact washer and bevelled hex head, with two useful highlight planes.
        washer, inset = ring(x, y, 0.0071, 12), ring(x, y, 0.0063, 12)
        solid(washer, washer, inset, (base, base+0.0008, base+0.0014), steel)
        hex_head, hex_top = ring(x, y, 0.0052, 6), ring(x, y, 0.0040, 6)
        solid(hex_head, hex_head, hex_top, (base+0.0014, base+0.0030, base+0.0042), steel)

    plate(-0.013, 0, 0.167, 0.163, 0.016, 0, 0.0030, 0.0009, flange)
    plate(-0.013, 0, 0.150, 0.146, 0.014, 0.0030, 0.0062, 0.0015, cover)
    for side in (-1, 1):
        y = side * 0.075
        plate(-0.013, y, 0.125, 0.040, 0.010, 0.0062, 0.0084, 0.0008, pad)
        for offset in (-0.025, -0.0125, 0, 0.0125, 0.025):
            plate(-0.013, y+offset, 0.110, 0.0034, 0.0022, 0.0084, 0.0098, 0.0007, rib)
        for x in (-0.1715, 0.1455):
            fastener(x, side * 0.125, 0.0030)
        y = side * 0.208
        pitch, half_width, cells = 0.043, 0.016, 9
        for cell in range(cells):
            x = -0.161 + pitch * cell
            half_pitch = pitch / 2
            outer = [(x+half_pitch, y), (x+half_pitch, y+half_width), (x, y+half_width),
                     (x-half_pitch, y+half_width), (x-half_pitch, y), (x-half_pitch, y-half_width),
                     (x, y-half_width), (x+half_pitch, y-half_width)]
            reserve(outer, 0, 0.0043)
            upper = loop(outer, 0.0043)
            lower = loop(outer, 0)
            opening = loop(ring(x, y, 0.0070, 8), 0.0043)
            inner = loop(ring(x, y, 0.0058, 8), 0.0030)
            foot = loop(ring(x, y, 0.0058, 8), 0.0004)
            for i in range(8):
                j = (i + 1) % 8
                # Only the two end cells expose a transverse wall.
                if i in (1, 2, 5, 6) or (cell == 0 and i in (3, 4)) or (cell == cells-1 and i in (0, 7)):
                    face((lower[i], lower[j], upper[j], upper[i]), strip)
                face((upper[i], upper[j], opening[j], opening[i]), strip)
            wall(opening, inner, strip)
            wall(inner, foot, bore)
            face(foot, bore)
        plate(0.387, side * 0.161, 0.027, 0.016, 0.007, 0, 0.0028, 0.0008, pad)
        plate(0.387, side * 0.161, 0.021, 0.010, 0.005, 0.0028, 0.0044, 0.0007, amber)

    surfaces = [BVHTree.FromPolygons(
        [vertex.co.copy() for vertex in part.data.vertices],
        [tuple(polygon.vertices) for polygon in part.data.polygons],
    ) for part in plate_parts]
    for x, y, _ in vertices:
        hits = [surface.ray_cast(Vector((x, y, top+0.02)), Vector((0, 0, -1)))[0] for surface in surfaces]
        if not any(hit is not None and abs(hit.z-top) <= 0.0001 for hit in hits):
            raise ValueError("Example detailing falls outside the pinned deck top")

    def separation(left, right):
        return max(max(a_min-b_max, b_min-a_max) for (a_min, a_max), (b_min, b_max) in zip(left, right))

    clearance = {}
    for name, parts in obstacles.items():
        if name == "300_mm_sensor_arch":
            # The arch spans the deck above the fittings. Bound individual
            # faces to distinguish its actual posts and braces from empty space.
            occupied = [extent([part.data.vertices[i].co for i in face.vertices])
                        for part in parts for face in part.data.polygons]
        else:
            occupied = [extent([vertex.co for vertex in part.data.vertices]) for part in parts]
        gap = min(separation(candidate, original) for candidate in footprints for original in occupied)
        if gap < 0.001:
            raise ValueError(f"Example deck hardware is too close to {name}: {gap:.6f} m")
        clearance[name] = round(gap, 6)

    mesh = bpy.data.meshes.new("Example deck hardware")
    mesh.from_pydata(vertices, [], faces)
    if mesh.validate():
        raise ValueError("Example deck hardware has invalid faces")
    mesh.update()
    for coating in coatings:
        coating.use_backface_culling = True
        mesh.materials.append(coating)
    for polygon, finish in zip(mesh.polygons, finishes):
        polygon.material_index = finish
    obj = bpy.data.objects.new("Example deck hardware", mesh)
    bpy.context.collection.objects.link(obj)
    return obj, clearance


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
obstacles = {}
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
    if name in ("user_rail", "300_mm_sensor_arch"):
        obstacles[name] = parts
    for part in parts:
        part.data.materials.append(coating)
        for face in part.data.polygons:
            face.material_index = 0
    body.extend(parts)
bracket_parts = geometry(sensor, base_from_front_laser_mount)
mount_check = check_deck_mount(plate_parts, bracket_parts)
optical = material("Hokuyo satin optical band", (0.020, 0.072, 0.087), 0.12, 0.28)
lens_faces = 0
for part in bracket_parts:
    part.data.materials.append(sensor_material)
    part.data.materials.append(optical)
    for face in part.data.polygons:
        # The pinned STL already has a cylindrical wall between these two
        # measured edges. Color its outward wall, leaving base and cap alone.
        heights = [part.data.vertices[index].co.z for index in face.vertices]
        outward = face.center.xy - base_from_front_laser_mount.translation.xy
        band = (
            0.2866 <= min(heights) < 0.289 and 0.313 < max(heights) <= 0.3152
            and abs(face.normal.z) < 0.35 and outward.length > 0.0165
            and face.normal.xy.dot(outward) > 0.75 * outward.length
        )
        face.material_index = int(band)
        lens_faces += int(band)
    body.append(part)
if not lens_faces:
    raise ValueError("The pinned sensor no longer has the expected curved optical wall")
body_size = aabb(body)
if not (0.9 < body_size[0] < 1.25 and 0.5 < body_size[1] < 0.9 and 0.45 < body_size[2] < 1):
    raise ValueError(f"Husky body orientation or scale disagrees with the source: {body_size}")
obstacles["hokuyo_ust10"] = bracket_parts
hardware, body_clearance = deck_hardware(plate_parts, obstacles)
body.append(hardware)
if aabb(body) != body_size:
    raise ValueError("Example deck hardware extends the vendor body envelope")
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
print({"bodySizeM": body_size, "hokuyoMount": mount_check, "deckClearanceM": body_clearance,
       "opticalBandFaces": lens_faces,
       "wheelSizeM": wheel_size, "wheelFaceMaterials": counts})
