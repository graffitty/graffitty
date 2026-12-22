"""Synthetic regressions for tools/bake_landscape.py: key-light shadows, spot
attenuation, and per-face chart isolation in the baked light atlas.

uv run --python 3.12 --with numpy --with embreex python -m unittest tools/tests/test_bake_landscape.py

Expected values restate the scene's lighting (key, fill, ambient,
Godot SpotLight3D attenuation, exposure 2^-1.8) independently of the baker.
"""
import contextlib
import io
import math
import sys
import unittest
from pathlib import Path
from unittest import mock

import numpy as np
from embreex.mesh_construction import TriangleMesh
from embreex.rtcore_scene import EmbreeScene

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import bake_landscape  # noqa: E402


def unit(v):
    v = np.asarray(v, "f8")
    return v / np.linalg.norm(v)


# Directions toward the key and fill lights.
KEY = unit([.3, -.35, -.88])
FILL = unit([-.5, -.35, -.6])
EXPOSURE = 2 ** -1.8
NO_LIGHTS = np.zeros((0, 12), "f")
# A small atlas keeps a bake to a few thousand rays.
SIZE = 128


def lambert(normal, sun=1.0):
    """Key (visible fraction `sun`) + fill + ambient, as the atlas stores it."""
    n = unit(normal)
    diffuse = sun * max(n @ KEY, 0) * np.array([1, .46, .16]) * (90000 / 38400)
    diffuse += max(n @ FILL, 0) * np.array([.55, .62, .78]) * (400 / 38400)
    ambient = np.array([.62, .66, .74]) * (9000 / 68248)
    return (diffuse / math.pi + ambient) * EXPOSURE


def spot(p, normal, light):
    """One Godot SpotLight3D's contribution, light packed as the baker reads it."""
    light = np.asarray(light, "f8")
    rel = light[:3] - p
    d = np.linalg.norm(rel)
    to_light = rel / d
    ndotl = unit(normal) @ to_light
    along = -to_light @ light[4:7]
    if d >= light[3] or ndotl <= 0 or along <= light[7]:
        return np.zeros(3)
    rim = max(1e-4, (1 - along) / (1 - light[7]))
    falloff = (1 - (d / light[3]) ** 4) ** 2 / d**2
    return light[8:11] * 4 * falloff * (1 - rim ** light[11]) * ndotl / math.pi * EXPOSURE


def quad(center, normal, half):
    """Two triangles wound so that cross(b - a, c - a) follows `normal`."""
    n = unit(normal)
    e1 = unit(np.cross([0, 1, 0] if abs(n[1]) < .9 else [1, 0, 0], n))
    e2 = np.cross(n, e1)
    c = np.asarray(center, "f8")
    p00, p10 = c - half * e1 - half * e2, c + half * e1 - half * e2
    p11, p01 = c + half * e1 + half * e2, c - half * e1 + half * e2
    return np.array([[p00, p10, p11], [p00, p11, p01]], "f")


def scene_of(tri):
    scene = EmbreeScene()
    # Keep the mesh alive with the scene.
    return scene, TriangleMesh(scene, np.ascontiguousarray(tri, "f"))


def shade(tri, points, normals, lights=NO_LIGHTS):
    scene, _mesh = scene_of(tri)
    return bake_landscape.shade(
        scene, np.asarray(points, "f"), np.asarray(normals, "f"), np.asarray(lights, "f"))


def quiet(fn, *args):
    with contextlib.redirect_stdout(io.StringIO()):
        return fn(*args)


def bake(tri, lights=NO_LIGHTS):
    with mock.patch.object(bake_landscape, "SIZE", SIZE):
        atlas, uv = quiet(bake_landscape.bake, np.asarray(tri, "f"), np.asarray(lights, "f"))
        _, _, _, origin, size, _ = quiet(bake_landscape.charts, np.asarray(tri, "f"))
    return atlas.astype("f8"), uv.astype("f8"), origin, size


def texels(atlas, uv):
    """UV to texel coordinates, texel centres on integers."""
    height, width = atlas.shape[:2]
    return np.asarray(uv) * [width, height] - .5


def sample(atlas, uv):
    """Linear, clamp-to-edge, level 0: the GPU's view of the atlas."""
    height, width = atlas.shape[:2]
    x, y = texels(atlas, uv)
    x0, y0 = math.floor(x), math.floor(y)
    fx, fy = x - x0, y - y0
    xs = np.clip([x0, x0 + 1], 0, width - 1)
    ys = np.clip([y0, y0 + 1], 0, height - 1)
    top = atlas[ys[0], xs[0]] * (1 - fx) + atlas[ys[0], xs[1]] * fx
    bottom = atlas[ys[1], xs[0]] * (1 - fx) + atlas[ys[1], xs[1]] * fx
    return (top * (1 - fy) + bottom * fy)[:3]


def sample_at(atlas, uv, tri, p):
    """The atlas at world point `p` on whichever triangle holds it."""
    for face, corners in enumerate(tri):
        a, b, c = corners.astype("f8")
        m = np.column_stack((b - a, c - a))
        (s, t), *_ = np.linalg.lstsq(m, p - a, rcond=None)
        if min(s, t, 1 - s - t) >= -1e-9:
            weights = np.array([1 - s - t, s, t])
            return sample(atlas, weights @ uv[face])
    raise AssertionError(f"{p} is on no triangle")


class ShadowOcclusion(unittest.TestCase):
    def test_an_occluder_toward_the_key_light_shadows_only_what_it_covers(self):
        occluder = quad(2 * KEY, KEY, .5)
        points = [[0, 0, 0], 3 * np.cross(KEY, [0, 1, 0])]
        rgb = shade(occluder, points, [KEY, KEY])
        np.testing.assert_allclose(rgb[0], lambert(KEY, sun=0), rtol=1e-5)
        np.testing.assert_allclose(rgb[1], lambert(KEY, sun=1), rtol=1e-5)

    def test_faces_turned_from_the_key_get_fill_and_ambient_only(self):
        normal = unit(-KEY + [0, 0, .1])
        rgb = shade(quad([50, 50, 50], KEY, 1), [[0, 0, 0]], [normal])
        np.testing.assert_allclose(rgb[0], lambert(normal), rtol=1e-5)
        self.assertLess(rgb[0][0], lambert(KEY)[0] / 4)

    def test_a_baked_receiver_keeps_the_occluder_footprint_and_never_shadows_itself(self):
        receiver = quad([0, 0, 0], KEY, 5)
        occluder = quad(3 * KEY, KEY, .5)
        tri = np.concatenate((receiver, occluder))
        atlas, uv, _, _ = bake(tri)
        e1 = unit(np.cross([0, 1, 0], KEY))
        e2 = np.cross(KEY, e1)
        lit, dark = lambert(KEY, sun=1), lambert(KEY, sun=0)
        # Inside the 1 m footprint, more than a texel from its edge.
        for p in (.15 * e1 + .1 * e2, -.1 * e1 - .15 * e2):
            np.testing.assert_allclose(sample_at(atlas, uv, receiver, p), dark, rtol=2e-3)
        # Open receiver, including both triangles and their shared diagonal.
        for p in (3 * e1 + 3 * e2, -3 * e1 + 2 * e2, 3 * e1 - 3 * e2, 2.5 * e1 + 2.5 * e2):
            np.testing.assert_allclose(sample_at(atlas, uv, receiver, p), lit, rtol=2e-3)


class SpotAttenuation(unittest.TestCase):
    # At the origin, pointing +X: range 10 m, 30 degree cone, attenuation 2.
    LIGHT = [0, 0, 0, 10, 1, 0, 0, math.cos(math.radians(30)), .5, 1, 2, 2]
    FAR = quad([1e3, 1e3, 1e3], [0, 1, 0], 1)

    def contribution(self, points, normals, light=None):
        light = np.asarray([light or self.LIGHT], "f")
        with_light = shade(self.FAR, points, normals, light)
        return with_light - shade(self.FAR, points, normals)

    def test_range_cone_and_incidence_follow_godot_spot_lights(self):
        a20, a29 = math.radians(20), math.radians(29)
        cases = [([d, 0, 0], [-1, 0, 0]) for d in (1, 2, 5, 9.5)]
        cases += [
            (3 * np.array([math.cos(a20), math.sin(a20), 0]), -np.array([math.cos(a20), math.sin(a20), 0])),
            (4 * np.array([math.cos(a29), 0, math.sin(a29)]), -np.array([math.cos(a29), 0, math.sin(a29)])),
            # Light arrives at 60 degrees from the normal.
            ([4, 0, 0], [-math.cos(math.radians(60)), math.sin(math.radians(60)), 0]),
        ]
        points, normals = zip(*cases)
        got = self.contribution(points, normals)
        for p, n, rgb in zip(points, normals, got):
            want = spot(np.asarray(p, "f8"), n, self.LIGHT)
            self.assertTrue((want > 0).all(), p)
            np.testing.assert_allclose(rgb, want, rtol=1e-4, err_msg=str(p))
        # Nearer, more central, more head-on: brighter.
        self.assertTrue((got[0] > got[1]).all() and (got[1] > got[2]).all())
        self.assertTrue((got[4] > got[5]).all())

    def test_outside_range_cone_or_facing_away_adds_nothing(self):
        a35 = math.radians(35)
        cases = [
            ([10.5, 0, 0], [-1, 0, 0]),
            (3 * np.array([math.cos(a35), math.sin(a35), 0]), -np.array([math.cos(a35), math.sin(a35), 0])),
            ([3, 0, 0], [1, 0, 0]),
            ([-3, 0, 0], [1, 0, 0]),
        ]
        points, normals = zip(*cases)
        np.testing.assert_array_equal(self.contribution(points, normals), 0)

    def test_falloff_reaches_zero_at_the_range(self):
        points = [[d, 0, 0] for d in (9, 9.9, 9.99)]
        got = self.contribution(points, [[-1, 0, 0]] * 3)[:, 0]
        self.assertTrue(got[0] > got[1] > got[2] > 0)
        self.assertLess(got[2], got[0] * 1e-2)


class ChartIsolation(unittest.TestCase):
    def setUp(self):
        # Two sides of a zero-thickness wall, a box, a sliver and a sub-texel face.
        self.tri = np.concatenate((
            quad([0, 0, 0], KEY, 1),
            quad([0, 0, 0], -KEY, 1),
            quad([4, 0, 0], [0, 1, 0], 1),
            quad([4, 0, 2], [1, 0, 0], .7),
            np.array([[[8, 0, 0], [13, 0, 0], [8, .001, .001]]], "f"),
            np.array([[[9, 1, 1], [9.001, 1, 1], [9, 1.001, 1]]], "f"),
        ))
        light = [6, 3, 1, 12, 0, -1, 0, math.cos(math.radians(70)), 3, 2, 1, 1]
        self.lights = np.asarray([light], "f")
        self.atlas, self.uv, self.origin, self.size = bake(self.tri, self.lights)

    def test_charts_are_disjoint_inside_the_atlas_and_fully_baked(self):
        height, width = self.atlas.shape[:2]
        owners = np.zeros((height, width), int)
        for (x, y), (w, h) in zip(self.origin, self.size):
            self.assertTrue(0 <= x and x + w <= width and 0 <= y and y + h <= height)
            owners[y:y + h, x:x + w] += 1
        self.assertLessEqual(owners.max(), 1)
        # Ambient light makes every baked texel positive; the rest stays empty.
        np.testing.assert_array_equal(self.atlas[..., 0] > 0, owners == 1)
        np.testing.assert_array_equal(self.atlas[..., 3], 0)

    def test_every_uv_stays_on_its_own_texel_centres(self):
        # A face's UVs span its own texel centres, so linear filtering anywhere
        # inside the face reads only its own chart.
        for face, ((x, y), (w, h)) in enumerate(zip(self.origin, self.size)):
            t = texels(self.atlas, self.uv[face])
            self.assertTrue((t[:, 0] >= x - 1e-3).all() and (t[:, 0] <= x + w - 1 + 1e-3).all(), face)
            self.assertTrue((t[:, 1] >= y - 1e-3).all() and (t[:, 1] <= y + h - 1 + 1e-3).all(), face)

    def shaded(self, face, weights):
        """`shade` at barycentric `weights` on `face`, a hair inside it as the baker samples."""
        weights = np.asarray(weights, "f8") * .9997 + .0001
        a, b, c = self.tri[face].astype("f8")
        n = unit(np.cross(b - a, c - a))
        return shade(self.tri, [weights @ self.tri[face]], [n], self.lights)[0]

    def test_the_two_sides_of_a_wall_keep_their_own_light(self):
        # Faces 0 and 1 face the key; 2 and 3 are their backs, in the same plane.
        centre = np.full(3, 1 / 3)
        front, back = self.shaded(0, centre), self.shaded(2, centre)
        self.assertGreater(front[0], 2 * back[0])
        for face in range(4):
            for weights in (centre, [.6, .2, .2], [.2, .6, .2], [.2, .2, .6]):
                got = sample(self.atlas, np.asarray(weights) @ self.uv[face])
                np.testing.assert_allclose(
                    got, self.shaded(face, weights), rtol=3e-3, err_msg=f"{face} {weights}")

    def test_vertex_uvs_carry_their_own_vertex_light(self):
        # The spot makes light vary across the faces it reaches, so a UV
        # handed to the wrong vertex reads the wrong value.
        varied = 0
        for face in range(8):
            want = [self.shaded(face, weights) for weights in np.eye(3)]
            for corner in range(3):
                got = sample(self.atlas, self.uv[face, corner])
                np.testing.assert_allclose(got, want[corner], rtol=3e-3, err_msg=f"{face}/{corner}")
            varied += np.ptp(np.asarray(want)[:, 0]) > 1e-3
        # At least the four box triangles face the spot.
        self.assertGreaterEqual(varied, 4)


if __name__ == "__main__":
    unittest.main()
