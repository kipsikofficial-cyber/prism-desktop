"""Blender 4.x / 5.x. Run in a new empty background process with --factory-startup."""
from pathlib import Path
import bpy
import json
import struct
import math
from mathutils import Vector

if not bpy.app.background:
    raise RuntimeError("Run as a background job to avoid modifying an open Blender document.")

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / 'dist' / 'models' / 'endoskeleton.glb'
OUT = ROOT / 'build' / 'endoskeleton'
OUT.mkdir(exist_ok=True, parents=True)
bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.gltf(filepath=str(SRC), import_shading='NORMALS', merge_vertices=False)
scene = bpy.context.scene
objects = {o.name: o for o in scene.objects if o.type == 'MESH'}
names = {'Frame', 'Skull', 'OpticR', 'OpticL', 'Mandible', 'RamR', 'RamL'}
if objects.keys() != names:
    raise ValueError(f'Unexpected model groups: {objects.keys()}')
for name, obj in objects.items():
    if not obj.data.color_attributes:
        raise ValueError('Missing baked visibility for ' + name)
    obj.select_set(True)
    obj.data.update()
    obj.data.calc_loop_triangles()
    print(name, len(obj.data.loop_triangles))

# Export the neutral pose in model coordinates, before adding offline rig and lights.
target = OUT / 'endoskeleton.glb'
kwargs = dict(filepath=str(target), export_format='GLB', use_selection=True,
              export_yup=True, export_animations=False, export_normals=True,
              export_materials='EXPORT', export_texcoords=False, export_cameras=False,
              export_lights=False, export_apply=True)
if 'export_vertex_color' in bpy.ops.export_scene.gltf.get_rna_type().properties:
    kwargs['export_vertex_color'] = 'ACTIVE'
else:
    kwargs['export_colors'] = True
bpy.ops.export_scene.gltf(**kwargs)
with target.open('rb') as file:
    head = file.read(20)
    assert head[:4] == b'glTF'
    doc = json.loads(file.read(struct.unpack_from('<I', head, 12)[0]))
    assert {node['name'] for node in doc['nodes']} == names
    for mesh in doc['meshes']:
        for primitive in mesh['primitives']:
            assert {'POSITION', 'NORMAL', 'COLOR_0'} <= primitive['attributes'].keys()

def to_scene(x, y, z):
    return Vector((x, -z, y)) * .00065

def pivot(name, xyz, parent=None):
    control = bpy.data.objects.new('Pivot.' + name, None)
    scene.collection.objects.link(control)
    control.empty_display_type = 'SPHERE'
    control.empty_display_size = .006
    control.location = to_scene(*xyz)
    bpy.context.view_layer.update()
    if parent:
        control.parent = parent
        control.matrix_parent_inverse = parent.matrix_world.inverted()
    bpy.context.view_layer.update()
    mesh = objects[name]
    mesh.parent = control
    mesh.matrix_parent_inverse = control.matrix_world.inverted()
    return control

skull = pivot('Skull', (0, -109, -20))
pivot('OpticL', (-52, 0, 90), skull)
pivot('OpticR', (52, 0, 90), skull)
pivot('Mandible', (0, -57, 41), skull)
skull.rotation_euler[1] = -.112
skull.rotation_euler[2] = -.12
for mat in bpy.data.materials:
    if not mat.node_tree:
        continue
    nodes = mat.node_tree.nodes
    bsdf = next((node for node in nodes if node.type == 'BSDF_PRINCIPLED'), None)
    if not bsdf:
        continue
    if mat.name in {'ruby', 'iris', 'core'}:
        bsdf.inputs['Emission Strength'].default_value = {'ruby': 1.4, 'iris': 4, 'core': 12}[mat.name]
        continue
    if mat.name == 'void':
        continue
    # Object-space brushed steel, with independent fine and coarse wear.
    tex = nodes.new('ShaderNodeTexCoord')
    tex.location = (-1040, -420)
    previous = None
    for i, (scale, strength, distance) in enumerate([(430, .19, .00022), (3300, .23, .000032)]):
        noise = nodes.new('ShaderNodeTexNoise')
        noise.location = (-800, -350 - i*320)
        noise.inputs['Scale'].default_value = scale
        noise.inputs['Detail'].default_value = 3
        bump = nodes.new('ShaderNodeBump')
        bump.location = (-540+i*220, -350-i*180)
        bump.inputs['Strength'].default_value = strength
        bump.inputs['Distance'].default_value = distance
        mat.node_tree.links.new(tex.outputs['Object'], noise.inputs['Vector'])
        mat.node_tree.links.new(noise.outputs['Fac'], bump.inputs['Height'])
        if previous:
            mat.node_tree.links.new(previous.outputs['Normal'], bump.inputs['Normal'])
        previous = bump
    mat.node_tree.links.new(previous.outputs['Normal'], bsdf.inputs['Normal'])

def aim(obj, point):
    obj.rotation_euler = (point - obj.location).to_track_quat('-Z', 'Y').to_euler()

def area(name, xyz, size, height, power, color):
    light = bpy.data.lights.new(name, 'AREA')
    light.shape = 'RECTANGLE'
    light.size, light.size_y, light.energy, light.color = size, height, power, color
    obj = bpy.data.objects.new(name, light)
    scene.collection.objects.link(obj)
    obj.location = xyz
    aim(obj, to_scene(0, -80, 0))

area('Overhead', (.24, -.25, .48), .44, .12, 8, (.78, .91, 1))
area('Cold rim', (.33, .24, .12), .09, .6, 12, (.56, .81, 1))
area('Tungsten strip', (-.42, -.14, .04), .07, .42, 4, (1, .60, .34))
area('Bounce', (.07, -.5, -.31), .54, .26, 2, (.59, .75, .88))
camera = bpy.data.objects.new('Portrait', bpy.data.cameras.new('Portrait'))
scene.collection.objects.link(camera)
camera.location = to_scene(0, -146, 1720)
camera.data.lens = 82.8
camera.data.sensor_fit = 'VERTICAL'
camera.data.sensor_height = 36
aim(camera, to_scene(0, -146, 0))
scene.camera = camera
scene.world = bpy.data.worlds.new('Studio')
scene.world.color = (.009, .015, .023)
scene.render.engine = 'CYCLES'
scene.cycles.samples = 48
scene.cycles.use_denoising = True
scene.render.resolution_x = 1440
scene.render.resolution_y = 1200
scene.render.resolution_percentage = 100
scene.render.image_settings.file_format = 'PNG'
scene.render.filepath = str(OUT / 'portrait.png')
bpy.ops.wm.save_as_mainfile(filepath=str(OUT / 'portrait.blend'))
print('Blender scene and GLB saved to', OUT)
