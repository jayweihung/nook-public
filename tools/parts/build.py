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


def tube(part, color, points, diameter, sides=4):
    """沿著一串點的圓條；sides 越小面越少（密的繞線用 1）"""
    curve = bpy.data.curves.new(part, "CURVE")
    curve.dimensions = "3D"
    curve.bevel_depth = diameter / 2
    curve.bevel_resolution = sides
    curve.use_fill_caps = True
    line = curve.splines.new("POLY")
    line.points.add(len(points) - 1)
    for i, p in enumerate(points):
        line.points[i].co = (*p, 1)
    obj = bpy.data.objects.new(part, curve)
    bpy.context.collection.objects.link(obj)
    bpy.context.view_layer.objects.active = obj
    obj.select_set(True)
    bpy.ops.object.convert(target="MESH")
    obj.select_set(False)
    return finish(bpy.context.object, part, color)


def wire(part, color, points, diameter):
    """照折線走的圓線（金屬腳）；轉角用圓弧"""
    return tube(part, color, rounded([Vector(p) for p in points], diameter * 1.5), diameter)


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


# ---- 可變電阻那一家（#1497）----


def arc(radius, a0, a1, y=0.0, z=0.0, steps=64):
    """正面（XZ 平面）上的一段圓弧；角度是度，0 朝右、90 朝上"""
    at = lambda i: math.radians(a0 + (a1 - a0) * i / steps)
    return [(radius * math.cos(at(i)), y, z + radius * math.sin(at(i))) for i in range(steps + 1)]


def helix(x0, x1, radius, turns, z, steps=14):
    """繞在橫管子上的電阻絲"""
    n = turns * steps
    turn = lambda i: math.tau * i / steps
    return [(x0 + (x1 - x0) * i / n, radius * math.cos(turn(i)), z + radius * math.sin(turn(i))) for i in range(n + 1)]


def tapped_resistor(d):
    mat = STYLE["materials"]
    length, r, z = d["body_length"], d["body_diameter"] / 2, d["stand_height"]
    cylinder("body", mat["ceramic"], r, length, (0, 0, z), axis="X", bevel=0.4)
    tube("winding", mat["copper"], helix(-length * 0.42, length * 0.42, r + d["wire_diameter"] / 2, d["turns"], z), d["wire_diameter"], sides=1)
    for name, x in (("end1", -length * 0.45), ("tap", d["tap_at"] * length), ("end2", length * 0.45)):
        cylinder(name, mat["metal"], r + d["wire_diameter"] + 0.15, d["band_width"], (x, 0, z), axis="X", bevel=0.2)
        box(name, mat["metal"], (d["lug_width"], 0.6, z - r), (x, 0, (z - r) / 2), bevel=0.1)
    return ["body", "winding", "end1", "tap", "end2"], []


def rheostat_slide(d):
    mat = STYLE["materials"]
    length, r = d["tube_length"], d["tube_diameter"] / 2
    end, wd = d["end_width"], d["wire_diameter"]
    z, rod_z = d["stand_height"], d["stand_height"] + r + d["rod_gap"]
    cylinder("core", mat["ceramic"], r, length, (0, 0, z), axis="X")
    tube("winding", mat["copper"], helix(-length * 0.44, length * 0.44, r + wd / 2, d["turns"], z), wd, sides=1)
    for side in (-1, 1):
        x = side * (length / 2 + end / 2)
        box("frame", mat["plastic"], (end, r * 2.6, rod_z + 3), (x, 0, (rod_z + 3) / 2), bevel=1.0)
    cylinder("rod", mat["metal"], 2.0, length + end, (0, 0, rod_z), axis="X")
    x = d["slider_at"] * length
    box("slider", mat["plastic"], (9, 9, 7), (x, 0, rod_z), bevel=1.0)
    box("slider", mat["brass"], (3, 3, rod_z - z - r - wd), (x, 0, (rod_z + z + r + wd) / 2), bevel=0.2)
    cylinder("knob", STYLE["signal"]["plus"], 3.5, 6, (x, 0, rod_z + 6), bevel=0.6)
    # 左下：電阻絲那一端；右上：導桿（等於滑臂）
    cylinder("terminal_a", mat["brass"], 3.0, 5, (-length / 2 - end / 2, -r * 1.3 - 2.5, z), axis="Y", bevel=0.5)
    cylinder("terminal_b", mat["brass"], 3.0, 5, (length / 2 + end / 2, -r * 1.3 - 2.5, rod_z), axis="Y", bevel=0.5)
    return ["core", "winding", "frame", "rod", "slider", "knob", "terminal_a", "terminal_b"], []


def rheostat_rotary(d):
    mat = STYLE["materials"]
    ring, thick, wd = d["ring_radius"], d["ring_thickness"], d["wire_diameter"]
    z = d["stand_height"] + ring
    cylinder("base", mat["plastic"], ring + thick, 3, (0, 3.0 + thick / 2, z), axis="Y", bevel=0.8)
    a0, a1 = -45, 225
    tube("core", mat["ceramic"], arc(ring, a0, a1, y=0.0, z=z), thick)
    # 環形線圈：繞著那段圓弧轉
    n = d["turns"] * 12
    coil = []
    for i in range(n + 1):
        a = math.radians(a0 + 6 + (a1 - a0 - 12) * i / n)
        b = math.tau * i / 12
        rr = ring + (thick / 2 + wd / 2) * math.cos(b)
        coil.append((rr * math.cos(a), (thick / 2 + wd / 2) * math.sin(b), z + rr * math.sin(a)))
    tube("winding", mat["copper"], coil, wd, sides=1)
    front = -thick / 2 - wd - 0.8
    at = math.radians(d["wiper_angle"])
    tip = (ring * math.cos(at), front, z + ring * math.sin(at))
    tube("wiper", mat["brass"], [(0, front, z), tip], 2.0)
    box("wiper", mat["brass"], (2.6, 2.0, 2.6), (tip[0], front + 0.7, tip[2]), bevel=0.3)
    cylinder("shaft", mat["metal"], 2.6, -front + 3, (0, (front + 3) / 2 - 0.5, z), axis="Y", bevel=0.3)
    cylinder("knob", mat["plastic"], 4.5, 4, (0, front - 3, z), axis="Y", bevel=0.8)
    # 兩支接線腳：繞線的起點、滑臂
    for name, x, top in (("end", ring * math.cos(math.radians(a0)), z + ring * math.sin(math.radians(a0))), ("wiper_pin", -ring * 0.2, z - ring * 0.55)):
        box(name, mat["metal"], (3.0, 0.8, top), (x, 0.5 if name == "end" else 2.0, top / 2), bevel=0.2)
    return ["base", "core", "winding", "wiper", "shaft", "knob", "end", "wiper_pin"], []


def potentiometer(d):
    mat = STYLE["materials"]
    r, h, z = d["body_diameter"] / 2, d["body_height"], d["pin_length"]
    pitch = d["pin_pitch"]
    cylinder("body", mat["metal"], r, h, (0, 0, z + h / 2), bevel=0.6)
    cylinder("bushing", mat["brass"], d["bushing_diameter"] / 2, d["bushing_height"], (0, 0, z + h + d["bushing_height"] / 2), bevel=0.3)
    top = z + h + d["bushing_height"]
    cylinder("shaft", mat["metal"], d["shaft_diameter"] / 2, d["shaft_length"], (0, 0, top + d["shaft_length"] / 2), bevel=0.4)
    box("slot", mat["plastic"], (d["shaft_diameter"] * 0.8, 0.8, 0.5), (0, 0, top + d["shaft_length"] + 0.1))
    # 三支腳從正面的接線板往下
    box("board", mat["ceramic"], (pitch * 2 + 3, 1.2, 4), (0, -r - 0.3, z + 2), bevel=0.2)
    xs = [-pitch, 0, pitch]
    for name, x in zip(("pin1", "wiper", "pin3"), xs):
        box(name, mat["metal"], (d["pin_width"], 0.5, z + 2), (x, -r - 1.1, (z + 2) / 2), bevel=0.1)
    return ["body", "bushing", "shaft", "slot", "board", "pin1", "wiper", "pin3"], xs


def trimmer(d):
    mat = STYLE["materials"]
    w, t, h, z = d["body_length"], d["body_width"], d["body_height"], d["pin_length"]
    pitch = d["pin_pitch"]
    box("body", mat["blue_coat"], (w, t, h), (0, 0, z + h / 2), bevel=0.3)
    x = -w / 2 + d["screw_diameter"] / 2 + 0.5
    top = z + h
    cylinder("screw", mat["brass"], d["screw_diameter"] / 2, d["screw_height"], (x, 0, top + d["screw_height"] / 2), bevel=0.15)
    box("slot", mat["plastic"], (d["screw_diameter"] * 0.9, 0.35, 0.3), (x, 0, top + d["screw_height"] + 0.02))
    xs = [-pitch, 0, pitch]
    for name, px in zip(("pin1", "wiper", "pin3"), xs):
        cylinder(name, mat["metal"], d["pin_diameter"] / 2, z, (px, 0, z / 2))
    return ["body", "screw", "slot", "pin1", "wiper", "pin3"], xs


def disc_leads(d, z):
    """圓片型的兩支腳：從片子下緣出來，撐開到腳距"""
    pitch, lead = d["lead_pitch"], d["lead_diameter"]
    for name, side in (("lead1", -1), ("lead2", 1)):
        x = side * pitch / 2
        wire(name, STYLE["materials"]["metal"], [(side * 0.8, side * 0.5, z), (side * 0.8, side * 0.5, z * 0.75), (x, 0, z * 0.45), (x, 0, 0)], lead)
    return [-pitch / 2, pitch / 2]


def disc(d, color):
    r, t, z = d["disc_diameter"] / 2, d["disc_thickness"], d["lead_length"]
    cylinder("body", color, r, t, (0, 0, z + r - 0.6), axis="Y", bevel=t * 0.4)
    legs = disc_leads(d, z + 0.4)
    return ["body", "lead1", "lead2"], legs


def thermistor(d):
    return disc(d, STYLE["materials"]["green_coat"])


def varistor(d):
    return disc(d, STYLE["materials"]["blue_coat"])


def photoresistor(d):
    mat = STYLE["materials"]
    r, t, z = d["disc_diameter"] / 2, d["disc_thickness"], d["lead_length"]
    mid = z + r - 0.3
    cylinder("body", mat["ceramic"], r, t, (0, 0, mid), axis="Y", bevel=0.25)
    # 感光面上那條彎來彎去的 CdS
    rows, gap = 7, r * 0.22
    path = []
    for i in range(rows):
        dz = (i - rows // 2) * gap
        half = math.sqrt(max(r * r * 0.72 - dz * dz, 0.1))
        side = 1 if i % 2 == 0 else -1
        path += [(-half * side, -t / 2 - 0.05, mid + dz), (half * side, -t / 2 - 0.05, mid + dz)]
    tube("track", mat["cds"], path, gap * 0.45, sides=2)
    legs = disc_leads(d, z + 0.3)
    return ["body", "track", "lead1", "lead2"], legs


# ---- 第二批（#1497）----


def axial(body_color, part, d, length, dia):
    """軸向、兩腳往下折的零件（二極體）：陽極在左，色帶靠陰極（右）"""
    mat = STYLE["materials"]
    pitch, z = STYLE["grid_mm"] * d["bend_pitch_grids"], d["stand_height"]
    cylinder(part, body_color, dia / 2, length, (0, 0, z), axis="X", bevel=dia * 0.15)
    for name, side in (("anode", -1), ("cathode", 1)):
        x = side * pitch / 2
        wire(name, mat["metal"], [(side * length / 2, 0, z), (x, 0, z), (x, 0, z - d["lead_down"])], d["lead_diameter"])
    return [-pitch / 2, pitch / 2]


def diode(d):
    mat = STYLE["materials"]
    length, dia = d["body_length"], d["body_diameter"]
    legs = axial(mat["plastic"], "body", d, length, dia)
    cylinder("band", mat["plastic_light"], dia / 2 * 1.02, length * 0.14, (length * 0.3, 0, d["stand_height"]), axis="X")
    return ["body", "band", "anode", "cathode"], legs


def zener(d):
    mat = STYLE["materials"]
    length, dia = d["body_length"], d["body_diameter"]
    legs = axial(mat["glass_red"], "glass", d, length, dia)
    cylinder("band", mat["plastic"], dia / 2 * 1.02, length * 0.16, (length * 0.28, 0, d["stand_height"]), axis="X")
    return ["glass", "band", "anode", "cathode"], legs


def patch(part, color, radius, a0, a1, z0, z1, steps=12):
    """貼在直立圓柱外面的一片弧面；角度是度，-90 朝正面"""
    at = [math.radians(a0 + (a1 - a0) * i / steps) for i in range(steps + 1)]
    pts = [(radius * math.cos(a), radius * math.sin(a), z) for z in (z0, z1) for a in at]
    faces = [(i, i + 1, i + steps + 2, i + steps + 1) for i in range(steps)]
    mesh = bpy.data.meshes.new(part)
    mesh.from_pydata(pts, [], faces)
    obj = bpy.data.objects.new(part, mesh)
    bpy.context.collection.objects.link(obj)
    return finish(obj, part, color, smooth=False)


def capacitor_electrolytic(d):
    mat = STYLE["materials"]
    r, h, pitch = d["diameter"] / 2, d["height"], d["lead_pitch"]
    z = d["cathode_length"] - 1
    cylinder("body", mat["blue_coat"], r, h, (0, 0, z + h / 2), bevel=0.6)
    cylinder("top", mat["metal"], r * 0.82, 0.3, (0, 0, z + h + 0.1))
    # 負極那一條：右前方一片貼著外殼的淺色弧面，上面寫 −
    patch("stripe", mat["plastic_light"], r + 0.05, -128, -88, z + h * 0.04, z + h * 0.96)
    patch("stripe_mark", mat["plastic"], r + 0.1, -118, -98, z + h / 2 - 0.35, z + h / 2 + 0.35)
    for name, side, long in (("positive", -1, d["anode_length"]), ("negative", 1, d["cathode_length"])):
        cylinder(name, mat["metal"], d["lead_diameter"] / 2, long, (side * pitch / 2, 0, z - long / 2))
    return ["body", "top", "stripe", "stripe_mark", "positive", "negative"], [-pitch / 2, pitch / 2]


def capacitor_ceramic(d):
    return disc(d, STYLE["materials"]["ceramic_cap"])


def inductor(d):
    mat = STYLE["materials"]
    r, length, wd, z = d["coil_diameter"] / 2, d["coil_length"], d["wire_diameter"], d["stand_height"]
    pitch = STYLE["grid_mm"] * d["bend_pitch_grids"]
    cylinder("core", mat["plastic"], r - wd / 2, length + 1, (0, 0, z), axis="X", bevel=0.3)
    tube("winding", mat["copper"], helix(-length / 2, length / 2, r, d["turns"], z), wd, sides=1)
    for name, side in (("lead1", -1), ("lead2", 1)):
        x = side * pitch / 2
        wire(name, mat["metal"], [(side * (length / 2 + 0.5), 0, z), (x, 0, z), (x, 0, z - d["lead_down"])], d["lead_diameter"])
    return ["core", "winding", "lead1", "lead2"], [-pitch / 2, pitch / 2]


def legs3(d, z, width, thick):
    pitch = d["pin_pitch"]
    xs = [-pitch, 0, pitch]
    for name, x in zip(("pin1", "pin2", "pin3"), xs):
        box(name, STYLE["materials"]["metal"], (width, thick, z), (x, 0, z / 2))
    return xs


def to92(d):
    mat = STYLE["materials"]
    r, h, z = d["body_diameter"] / 2, d["body_height"], d["pin_length"]
    body = cylinder("body", mat["plastic"], r, h, (0, 0, z + h / 2), bevel=0.3)
    # 正面削平（印字那一面）
    bpy.ops.mesh.primitive_cube_add(size=r * 4, location=(0, -r * 2 - d["flat_depth"], z + h / 2))
    cut = bpy.context.object
    b = body.modifiers.new("flat", "BOOLEAN")
    b.operation, b.object = "DIFFERENCE", cut
    bpy.context.view_layer.objects.active = body
    bpy.ops.object.modifier_apply(modifier=b.name)
    bpy.data.objects.remove(cut)
    finish(body, "body", mat["plastic"])
    xs = legs3(d, z, d["pin_width"], d["pin_thickness"])
    return ["body", "pin1", "pin2", "pin3"], xs


def to220(d):
    mat = STYLE["materials"]
    w, t, h, z = d["body_width"], d["body_thickness"], d["body_height"], d["pin_length"]
    box("body", mat["plastic"], (w, t, h), (0, 0, z + h / 2), bevel=0.3)
    th, tz = d["tab_height"], z + h
    tab = box("tab", mat["metal"], (w, d["tab_thickness"], th), (0, t / 2 - d["tab_thickness"] / 2, tz + th / 2), bevel=0.2)
    bpy.ops.mesh.primitive_cylinder_add(vertices=SEG, radius=d["hole_diameter"] / 2, depth=t * 3, location=(0, 0, tz + th * 0.55), rotation=(math.pi / 2, 0, 0))
    cut = bpy.context.object
    b = tab.modifiers.new("hole", "BOOLEAN")
    b.operation, b.object = "DIFFERENCE", cut
    bpy.context.view_layer.objects.active = tab
    bpy.ops.object.modifier_apply(modifier=b.name)
    bpy.data.objects.remove(cut)
    finish(tab, "tab", mat["metal"], smooth=False)
    xs = legs3(d, z, d["pin_width"], d["pin_thickness"])
    return ["body", "tab", "pin1", "pin2", "pin3"], xs


def dip8(d):
    mat = STYLE["materials"]
    length, width, h, z = d["body_length"], d["body_width"], d["body_height"], d["stand_height"]
    pitch, row = d["pin_pitch"], d["row_spacing"]
    top = z + h
    box("body", mat["plastic"], (length, width, h), (0, 0, z + h / 2), bevel=0.3)
    # 缺口在左端、圓點在第 1 腳旁邊
    cylinder("notch", mat["metal"], 1.0, 0.2, (-length / 2 + 1.0, 0, top + 0.05))
    cylinder("dot", mat["plastic_light"], 0.5, 0.2, (-pitch * 1.5, -width / 2 + 1.1, top + 0.05))
    xs = [(i - 1.5) * pitch for i in range(4)]
    names = []
    # 第 1 腳左下，逆時針數到第 8 腳左上
    for i, (x, side) in enumerate([(x, -1) for x in xs] + [(x, 1) for x in reversed(xs)], 1):
        name, y = f"pin{i}", side * row / 2
        box(name, mat["metal"], (d["pin_width"], (row - width) / 2 + 0.3, d["pin_thickness"]), (x, side * (width / 2 + (row - width) / 4), z + h / 2))
        box(name, mat["metal"], (d["pin_width"], d["pin_thickness"], z + h / 2), (x, y, (z + h / 2) / 2))
        names.append(name)
    return ["body", "notch", "dot", *names], xs


PARTS = {
    "resistor": resistor,
    "led": led,
    "battery": battery,
    "switch": switch,
    "tapped_resistor": tapped_resistor,
    "rheostat_slide": rheostat_slide,
    "rheostat_rotary": rheostat_rotary,
    "potentiometer": potentiometer,
    "trimmer": trimmer,
    "thermistor": thermistor,
    "photoresistor": photoresistor,
    "varistor": varistor,
    "diode": diode,
    "zener": zener,
    "capacitor_electrolytic": capacitor_electrolytic,
    "capacitor_ceramic": capacitor_ceramic,
    "inductor": inductor,
    "to92": to92,
    "to220": to220,
    "dip8": dip8,
}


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
