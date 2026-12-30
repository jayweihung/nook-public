"""零件立體圖：用程式建模，尺寸讀 dims.json（規格書）、顏色和材質讀 style.json（#1452 行動 54）。

用 mac-gpu 的固定指令在 Mac Studio 背景跑（沙箱裡，路徑見 #1452 行動 53）：指令最後 -- 後面接零件名（不接是全部），
GLB 寫進環境變數 BLEND_OUT 那一層。

每個零件出一個 <名字>.glb；每個「部位」是一個材質，材質名就是部位名（App 照名字點、換色、發亮）。
出完核對尺寸、腳距、部位名字、面數，有一項不對就以非 0 結束。
座標：Blender 裡 Z 向上、正面朝 -Y（匯出 glTF 後正面朝 +Z，就是 App 的鏡頭那一邊）。單位毫米。
"""

import json
import math
import os
import sys
from pathlib import Path

import bpy
from mathutils import Vector

HERE = Path(__file__).resolve().parent
STYLE = json.loads((HERE / "style.json").read_text(encoding="utf-8"))
DIMS = json.loads((HERE / "dims.json").read_text(encoding="utf-8"))
SEG = STYLE["segments"]


def rgb(hex_color):
    """#rrggbb（sRGB）→ Blender 材質要的線性值"""
    lin = lambda c: c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4
    return tuple(lin(int(hex_color[i : i + 2], 16) / 255) for i in (1, 3, 5)) + (1.0,)


def material(part, color):
    m = bpy.data.materials.new(part)
    m.use_nodes = True
    m.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = rgb(color)
    return m


def finish(obj, part, color, smooth=True):
    """同一個部位的幾塊共用一個材質"""
    m = bpy.data.materials.get(part) or material(part, color)
    obj.data.materials.clear()
    obj.data.materials.append(m)
    if smooth:
        bpy.context.view_layer.objects.active = obj
        obj.select_set(True)
        bpy.ops.object.shade_auto_smooth(angle=math.radians(35))
        obj.select_set(False)
    return obj


def cylinder(part, color, radius, depth, at, axis="Z", bevel=0.0):
    turn = {"X": (0, math.pi / 2, 0), "Y": (math.pi / 2, 0, 0), "Z": (0, 0, 0)}[axis]
    bpy.ops.mesh.primitive_cylinder_add(vertices=SEG, radius=radius, depth=depth, location=at, rotation=turn)
    obj = bpy.context.object
    if bevel:
        b = obj.modifiers.new("bevel", "BEVEL")
        b.width, b.segments = bevel, 3
        bpy.ops.object.modifier_apply(modifier=b.name)
    return finish(obj, part, color)


def box(part, color, size, at, bevel=0.0):
    bpy.ops.mesh.primitive_cube_add(size=1, location=at)
    obj = bpy.context.object
    obj.scale = size
    bpy.ops.object.transform_apply(location=False, rotation=False, scale=True)
    if bevel:
        b = obj.modifiers.new("bevel", "BEVEL")
        b.width, b.segments = bevel, 2
        bpy.ops.object.modifier_apply(modifier=b.name)
    return finish(obj, part, color)


def wire(part, color, points, diameter):
    """照折線走的圓線（金屬腳）；轉角用圓弧"""
    curve = bpy.data.curves.new(part, "CURVE")
    curve.dimensions = "3D"
    curve.bevel_depth = diameter / 2
    curve.bevel_resolution = 4
    curve.use_fill_caps = True
    line = curve.splines.new("POLY")
    pts = rounded([Vector(p) for p in points], diameter * 1.5)
    line.points.add(len(pts) - 1)
    for i, p in enumerate(pts):
        line.points[i].co = (*p, 1)
    obj = bpy.data.objects.new(part, curve)
    bpy.context.collection.objects.link(obj)
    bpy.context.view_layer.objects.active = obj
    obj.select_set(True)
    bpy.ops.object.convert(target="MESH")
    obj.select_set(False)
    return finish(bpy.context.object, part, color)


def rounded(points, radius, steps=6):
    out = [points[0]]
    for a, b, c in zip(points, points[1:], points[2:]):
        r = min(radius, (b - a).length / 2, (c - b).length / 2)
        p, q = b + (a - b).normalized() * r, b + (c - b).normalized() * r
        out += [p.lerp(b, t).lerp(b.lerp(q, t), t) for t in (i / steps for i in range(steps + 1))]
    out.append(points[-1])
    return out


# ---- 零件 ----
# 每個回 (部位名字, 腳在格子上的 x 座標)


def resistor(d):
    mat = STYLE["materials"]
    length, dia, lead = d["body_length"], d["body_diameter"], d["lead_diameter"]
    pitch = STYLE["grid_mm"] * d["bend_pitch_grids"]
    z = d["stand_height"]
    cylinder("body", mat["epoxy"], dia / 2, length, (0, 0, z), axis="X", bevel=dia * 0.18)
    # 色環：預設 1 kΩ ±5%（棕黑紅金），App 照阻值換色
    for i, (at, color) in enumerate(zip((-0.30, -0.14, 0.02, 0.30), ("brown", "black", "red", "gold")), 1):
        cylinder(f"band{i}", STYLE["bands"][color], dia / 2 * 1.015, length * 0.08, (at * length, 0, z), axis="X")
    for name, side in (("lead1", -1), ("lead2", 1)):
        x = side * pitch / 2
        wire(name, mat["metal"], [(side * length / 2, 0, z), (x, 0, z), (x, 0, z - d["lead_down"])], lead)
    return ["body", "band1", "band2", "band3", "band4", "lead1", "lead2"], [-pitch / 2, pitch / 2]


def led(d):
    mat = STYLE["materials"]
    r, flange_r = d["dome_diameter"] / 2, d["flange_diameter"] / 2
    pitch, lead = d["lead_pitch"], d["lead_side"]
    z0 = d["stand_height"]
    z1 = z0 + d["flange_thickness"]
    tube = d["body_height"] - d["flange_thickness"] - r
    color = STYLE["led"]["red"]
    flange = cylinder("flange", color, flange_r, d["flange_thickness"], (0, 0, z0 + d["flange_thickness"] / 2))
    # 陰極那側削平
    bpy.ops.mesh.primitive_cube_add(size=flange_r * 2, location=(flange_r + d["flat_offset"], 0, z0))
    cut = bpy.context.object
    b = flange.modifiers.new("flat", "BOOLEAN")
    b.operation, b.object = "DIFFERENCE", cut
    bpy.context.view_layer.objects.active = flange
    bpy.ops.object.modifier_apply(modifier=b.name)
    bpy.data.objects.remove(cut)
    # 切完多一個空的材質格，重設成只有自己那一個
    finish(flange, "flange", color)
    cylinder("lens", color, r, tube, (0, 0, z1 + tube / 2))
    bpy.ops.mesh.primitive_uv_sphere_add(segments=SEG, ring_count=SEG // 2, radius=r, location=(0, 0, z1 + tube))
    dome = bpy.context.object
    for v in dome.data.vertices:
        v.co.z = max(v.co.z, 0)
    finish(dome, "lens", color)
    # 長腳是陽極（左），短腳是陰極（右，削平那側）
    for name, side, long in (("anode", -1, d["anode_length"]), ("cathode", 1, d["cathode_length"])):
        x = side * pitch / 2
        box(name, mat["metal"], (lead, lead, long), (x, 0, z0 - long / 2))
    return ["lens", "flange", "anode", "cathode"], [-pitch / 2, pitch / 2]


def battery(d):
    mat = STYLE["materials"]
    r, length = d["diameter"] / 2, d["length"]
    nub, nub_r = d["button_height"], d["button_diameter"] / 2
    body = length - nub
    cylinder("body", mat["plastic"], r, body * 0.82, (0, 0, body * 0.41), bevel=0.5)
    cylinder("label", STYLE["signal"]["plus"], r * 0.999, body * 0.18, (0, 0, body * 0.91), bevel=0.5)
    cylinder("positive", mat["metal"], nub_r, nub, (0, 0, body + nub / 2), bevel=0.25)
    cylinder("negative", mat["metal"], r * 0.72, 0.4, (0, 0, 0.15), bevel=0.1)
    # 不只靠顏色：正面寫 + 和 −（浮在殼上的小條）
    for part, z, upright in (("positive", body * 0.91, True), ("negative", body * 0.09, False)):
        box(part, mat["plastic_light"], (r * 0.7, 0.4, r * 0.18), (0, -r, z))
        if upright:
            box(part, mat["plastic_light"], (r * 0.18, 0.4, r * 0.7), (0, -r, z))
    return ["body", "label", "positive", "negative"], []


def switch(d):
    mat = STYLE["materials"]
    w, depth, h = d["body_length"], d["body_width"], d["body_height"]
    pitch, z = d["pin_pitch"], d["pin_length"]
    box("body", mat["metal"], (w, depth, h), (0, 0, z + h / 2), bevel=0.25)
    # 撥到左邊：中間腳接 pin1
    box(
        "actuator",
        mat["plastic"],
        (d["actuator_length"], d["actuator_width"], d["actuator_height"]),
        (-d["travel"] / 2, 0, z + h + d["actuator_height"] / 2),
        bevel=0.2,
    )
    xs = [-pitch, 0, pitch]
    for name, x in zip(("pin1", "common", "pin3"), xs):
        box(name, mat["metal"], (d["pin_width"], d["pin_thickness"], z), (x, 0, z / 2))
    return ["body", "actuator", "pin1", "common", "pin3"], xs


PARTS = {"resistor": resistor, "led": led, "battery": battery, "switch": switch}


def check(name, d, parts, legs):
    """回錯誤清單：尺寸、腳距、部位名字、面數"""
    bad = []
    objs = [o for o in bpy.context.scene.objects if o.type == "MESH"]
    used = {m.name for o in objs for m in o.data.materials}
    if used != set(parts):
        bad.append(f"部位名字不對：{sorted(used ^ set(parts))}")
    tris = 0
    graph = bpy.context.evaluated_depsgraph_get()
    for o in objs:
        mesh = o.evaluated_get(graph).to_mesh()
        mesh.calc_loop_triangles()
        tris += len(mesh.loop_triangles)
    if tris > STYLE["max_triangles"]:
        bad.append(f"三角形 {tris} 超過 {STYLE['max_triangles']}")
    pts = [o.matrix_world @ v.co for o in objs for v in o.data.vertices]
    size = [max(p[i] for p in pts) - min(p[i] for p in pts) for i in range(3)]
    for axis, key in d["check"].items():
        want = d[key]
        got = size["xyz".index(axis)]
        if abs(got - want) > 0.15:
            bad.append(f"{axis} 方向 {got:.2f} mm，規格書 {key} 是 {want} mm")
    grid = STYLE["grid_mm"]
    for a, b in zip(legs, legs[1:]):
        steps = (b - a) / grid
        if abs(steps - round(steps)) > 0.01:
            bad.append(f"腳距 {b - a:.2f} mm 不是 {grid} 的整數倍")
    print(f"{name}: {size[0]:.2f} × {size[1]:.2f} × {size[2]:.2f} mm，{tris} 三角形，部位 {parts}")
    return bad


def main():
    out = Path(os.environ["BLEND_OUT"])
    names = [a for a in sys.argv[1:] if a in PARTS] or list(PARTS)
    failed = []
    for name in names:
        bpy.ops.wm.read_factory_settings(use_empty=True)
        parts, legs = PARTS[name](DIMS[name])
        failed += [f"{name}: {e}" for e in check(name, DIMS[name], parts, legs)]
        for o in bpy.context.scene.objects:
            o.location *= STYLE["unit_m"]
            o.scale *= STYLE["unit_m"]
        bpy.ops.export_scene.gltf(
            filepath=str(out / f"{name}.glb"),
            export_format="GLB",
            export_apply=True,
            export_yup=True,
            export_materials="EXPORT",
        )
    if failed:
        sys.exit("\n".join(failed))


main()
