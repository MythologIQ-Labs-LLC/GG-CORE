import unittest

import numpy as np

from fixed_reference import Config, FrozenStack, mix


class FixedReferenceTests(unittest.TestCase):
    def assertCacheEqual(self, left, right):
        self.assertEqual(len(left), len(right))
        for left_layer, right_layer in zip(left, right):
            self.assertEqual(len(left_layer), len(right_layer))
            for left_entry, right_entry in zip(left_layer, right_layer):
                for l, r in zip(left_entry, right_entry):
                    np.testing.assert_array_equal(l, r)

    def setUp(self):
        self.tokens = [np.array([1., -2., 3., 4.]), np.array([-2., 1., 1., 0.]),
                       np.array([4., 2., -1., 3.])]

    def test_norm_matching(self):
        dst, src = np.array([3., 4.]), np.array([0., 2.])
        np.testing.assert_allclose(mix(dst, src, alpha=.4), [3., 6.])
        np.testing.assert_allclose(mix(dst, src, alpha=.4, beta=.6), [1.8, 4.4])
        np.testing.assert_allclose(mix(dst, src, alpha=1., beta=0.), [0., 5.])
        np.testing.assert_array_equal(mix([0., 0.], src, alpha=.4), [0., 0.])
        np.testing.assert_array_equal(mix(dst, [0., 0.], alpha=0.), dst)

    def test_zero_feedback_exact_baseline(self):
        stack = FrozenStack(Config(alpha=0))
        replay, baseline = stack.open_sequence("r"), stack.open_sequence("b", replay=False)
        for position, token in enumerate(self.tokens):
            r, b = replay.step("r", position, token), baseline.step("b", position, token)
            np.testing.assert_array_equal(r.readout, b.readout)
            self.assertCacheEqual(replay.snapshot(), baseline.snapshot())

    def test_same_position_upper_layer_replacement(self):
        config = Config(destination=1, source=3, alpha=.4)
        stack = FrozenStack(config)
        seq = stack.open_sequence("r")
        baseline = FrozenStack(Config(destination=1, source=3, alpha=0)).open_sequence(
            "b", replay=False)
        r = seq.step("r", 0, self.tokens[0])
        b = baseline.step("b", 0, self.tokens[0])
        expected = mix(b.first_residuals[1], b.first_residuals[3], alpha=.4)
        np.testing.assert_array_equal(r.injected_residual, expected)
        np.testing.assert_array_equal(r.readout, b.readout)
        cache, base_cache = seq.snapshot(), baseline.snapshot()
        self.assertCacheEqual(cache[:2], base_cache[:2])
        self.assertEqual([len(layer) for layer in cache], [1] * config.layers)
        np.testing.assert_array_equal(cache[2][0][0], expected @ stack._weights[2][1])
        self.assertFalse(np.array_equal(cache[2][0][0], base_cache[2][0][0]))
        # Next token observes the replayed cache rather than a duplicate slot.
        r2 = seq.step("r", 1, self.tokens[1])
        b2 = baseline.step("b", 1, self.tokens[1])
        self.assertGreater(np.linalg.norm(r2.readout - b2.readout), 1e-10)
        self.assertEqual([len(layer) for layer in seq.snapshot()], [2] * config.layers)
        self.assertCacheEqual(tuple(layer[:1] for layer in seq.snapshot()), cache)

    def test_independent_interleaved_sequences_and_prefix(self):
        stack = FrozenStack(Config())
        a, b, solo = [stack.open_sequence(name) for name in ("a", "b", "solo")]
        for i, token in enumerate(self.tokens):
            ar = a.step("a", i, token)
            b.step("b", i, token * -2)
            sr = solo.step("solo", i, token)
            np.testing.assert_array_equal(ar.readout, sr.readout)
            self.assertCacheEqual(a.snapshot(), solo.snapshot())
        prefix = stack.open_sequence("prefix")
        first = prefix.step("prefix", 0, self.tokens[0])
        first_readout = first.readout.copy()
        other = stack.open_sequence("different_suffix")
        expected = other.step("different_suffix", 0, self.tokens[0]).readout
        retained = prefix.snapshot()
        prefix.step("prefix", 1, self.tokens[1] * 3)
        other.step("different_suffix", 1, -self.tokens[1])
        np.testing.assert_array_equal(first.readout, first_readout)
        np.testing.assert_array_equal(first.readout, expected)
        self.assertCacheEqual(tuple(layer[:1] for layer in prefix.snapshot()), retained)

    def test_boundaries_and_atomic_refusal(self):
        stack = FrozenStack(Config(layers=2, source=1, destination=0))
        seq = stack.open_sequence("s")
        with self.assertRaises(ValueError):
            stack.open_sequence("s")
        for name, position, token in [
            ("other", 0, self.tokens[0]), ("s", 1, self.tokens[0]),
            ("s", -1, self.tokens[0]), ("s", True, self.tokens[0]),
            ("s", 0, [1., 2.]), ("s", 0, [1., 2., 3., np.nan]),
            ("s", 0, [1., 2., 3., np.inf]), ("s", 0, [1j] * 4),
            ("s", 0, np.zeros(4)),  # zero source makes nonzero feedback undefined
        ]:
            with self.subTest(name=name, position=position, token=token):
                with self.assertRaises(ValueError):
                    seq.step(name, position, token)
                self.assertEqual(seq.length, 0)
        step = seq.step("s", 0, self.tokens[0])
        cache = seq.snapshot()
        with self.assertRaises(ValueError):
            seq.step("s", 0, self.tokens[1])
        with self.assertRaises(ValueError):
            seq.step("s", 2, self.tokens[1])
        self.assertCacheEqual(seq.snapshot(), cache)
        # Returned diagnostics may be modified without changing the cache.
        step.readout[:] = 0
        step.first_residuals[0][:] = 0
        step.injected_residual[:] = 0
        seq.snapshot()[0][0][0][:] = 0
        self.assertCacheEqual(seq.snapshot(), cache)
        seq.close()
        with self.assertRaises(ValueError):
            seq.step("s", 1, self.tokens[1])
        fresh = stack.open_sequence("s")
        self.assertEqual(fresh.length, 0)
        seq.close()  # stale close must not close the replacement
        with self.assertRaises(ValueError):
            stack.open_sequence("s")
        with self.assertRaises(ValueError):
            seq.step("s", 1, self.tokens[1])
        fresh.step("s", 0, self.tokens[0])
        self.assertEqual(fresh.length, 1)

    def test_finite_mixing_and_invalid_configuration(self):
        for kwargs in [
            {"layers": 2, "destination": 0, "source": 2},
            {"destination": 1, "source": 1}, {"destination": -1},
            {"width": 0}, {"alpha": np.inf}, {"alpha": -1}, {"beta": np.nan},
            {"seed": -1},
        ]:
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                Config(**kwargs)
        for source in [[], [0., 0.], [np.inf, 2.], [np.nan, 2.], [1j, 2.]]:
            with self.subTest(source=source), self.assertRaises(ValueError):
                mix([3., 4.], source, alpha=.2)
        with self.assertRaises(ValueError):
            mix([3., 4.], [0., 2.], alpha=0., beta=1e308)
        invalid = FrozenStack(Config(alpha=1e308)).open_sequence("overflow")
        with self.assertRaises(ValueError):
            invalid.step("overflow", 0, self.tokens[0])
        self.assertEqual(invalid.length, 0)
        self.assertEqual(invalid.snapshot(), ((), (), (), ()))
        with self.assertRaises(ValueError):
            FrozenStack(Config()).open_sequence("baseline", replay=False)


if __name__ == "__main__":
    unittest.main()
