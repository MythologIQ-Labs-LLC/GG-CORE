import unittest
from dataclasses import replace
from unittest.mock import patch

import numpy as np

from shared_attention import (Lease, PrefixIdentity, PrefixPool, dense_reference,
                              grouped_blocked, grouped_full, _merge)

ATOL, RTOL = 2e-6, 3e-4


def fixture(b=4, p=19, t=13, d=16, seed=344):
    r = np.random.default_rng(seed)
    return tuple(r.normal(size=s).astype(np.float32)
                 for s in ((b, d), (p, d), (p, d), (b, t, d), (b, t, d)))


def identity(p, domain="scope-A"):
    return PrefixIdentity(domain, "a"*64, "b"*64, "c"*64, "d"*64, tuple(range(p)))


class AttentionTests(unittest.TestCase):
    def assert_parity(self, arrays, lengths, tiles=(1, 3, 7, 256)):
        ref = dense_reference(*arrays, lengths)
        np.testing.assert_allclose(grouped_full(*arrays, lengths), ref, atol=ATOL, rtol=RTOL)
        for tile in tiles:
            np.testing.assert_allclose(grouped_blocked(*arrays, lengths, tile=tile),
                                       ref, atol=ATOL, rtol=RTOL)

    def test_ragged_tails_and_masked_entire_tiles(self):
        self.assert_parity(fixture(), (0, 1, 7, 13))

    def test_zero_prefix_and_tail(self):
        self.assert_parity(fixture(p=0), (1, 2, 7, 13))
        self.assert_parity(fixture(t=0), (0, 0, 0, 0))

    def test_long_context_and_nonmultiple_tile(self):
        arrays = fixture(b=8, p=511, t=39, d=32)
        self.assert_parity(arrays, (0, 1, 8, 15, 16, 17, 38, 39), (7, 64, 256, 8192))

    def test_dominant_tail_and_prefix_share_one_normalizer(self):
        # Three rows: dominant tail, dominant prefix, exactly equal logits.
        q = np.array([[100.], [-100.], [0.]], dtype=np.float32)
        pk = np.array([[0.], [0.]], dtype=np.float32)
        pv = np.array([[2.], [4.]], dtype=np.float32)
        tk = np.ones((3, 1, 1), dtype=np.float32)
        tv = np.full((3, 1, 1), 12, dtype=np.float32)
        arrays = q, pk, pv, tk, tv
        self.assert_parity(arrays, (1, 1, 1))
        np.testing.assert_allclose(grouped_blocked(*arrays, (1,1,1), tile=1).ravel(),
                                   [12, 3, 6], atol=ATOL, rtol=RTOL)

    def test_large_logit_shift_and_no_cross_sequence_tail(self):
        q,pk,pv,tk,tv=fixture(b=4,p=19,t=13,d=8)
        q *= 50; pk *= 30; tk *= 30
        self.assert_parity((q,pk,pv,tk,tv), (0,1,9,13))
        a=grouped_blocked(q,pk,pv,tk,tv,(0,1,9,13),tile=3)
        tv[2] += 100
        b=grouped_blocked(q,pk,pv,tk,tv,(0,1,9,13),tile=3)
        np.testing.assert_array_equal(a[[0,1,3]],b[[0,1,3]])
        self.assertFalse(np.allclose(a[2],b[2]))

    def test_padding_is_not_context(self):
        q,pk,pv,tk,tv=fixture()
        lengths=(0, 1, 2, 3)
        a=grouped_blocked(q,pk,pv,tk,tv,lengths,tile=2)
        for i,n in enumerate(lengths):
            tk[i,n:]=10000;tv[i,n:]=10000
        b=grouped_blocked(q,pk,pv,tk,tv,lengths,tile=2)
        np.testing.assert_array_equal(a,b)

    def test_invalid_inputs_refuse(self):
        a=fixture()
        for bad in ((0,1,2,14),(True,1,2,3),[0,1,2,3],(0,1,2)):
            with self.assertRaises(ValueError):
                grouped_blocked(*a,bad)
        for tile in (False,0,8193):
            with self.assertRaises(ValueError):
                grouped_blocked(*a,(0,1,2,3),tile=tile)
        with self.assertRaises(ValueError):
            grouped_blocked(*fixture(p=0),(0,1,2,3))
        q,pk,pv,tk,tv=fixture()
        with self.assertRaises(ValueError):
            grouped_full(q.astype(np.float64),pk,pv,tk,tv,(1,1,1,1))
        pk[0,0]=np.nan
        with self.assertRaises(ValueError):
            grouped_blocked(q,pk,pv,tk,tv,(1,1,1,1))

    def test_nonfinite_matmul_refuses(self):
        q,pk,pv,tk,tv=fixture()
        q.fill(np.finfo(np.float32).max);pk.fill(np.finfo(np.float32).max)
        with np.errstate(over="ignore",invalid="ignore"):
            with self.assertRaises((ValueError,FloatingPointError)):
                grouped_blocked(q,pk,pv,tk,tv,(1,1,1,1))

    def test_score_tiles_are_bounded(self):
        import shared_attention
        observed=[]
        def wrapped(m,z,a,scores,values,batched):
            observed.append(scores.shape)
            return _merge(m,z,a,scores,values,batched)
        with patch.object(shared_attention,"_merge",wrapped):
            a=fixture(b=8,p=513,t=129)
            grouped_blocked(*a,tuple([129]*8),tile=64)
        self.assertEqual(len(observed),12)
        self.assertTrue(all(b==8 and 0<n<=64 for b,n in observed))

    def test_query_count_invariance(self):
        q,pk,pv,tk,tv=fixture(b=4)
        a=grouped_blocked(q,pk,pv,tk,tv,(3,7,8,10),tile=5)
        for i,n in enumerate((3,7,8,10)):
            b=grouped_blocked(q[i:i+1],pk,pv,tk[i:i+1],tv[i:i+1],(n,),tile=5)
            np.testing.assert_allclose(a[i],b[0],atol=ATOL,rtol=RTOL)


class PoolTests(unittest.TestCase):
    def setUp(self):
        self.q,self.k,self.v,self.tk,self.tv=fixture(b=2)
        self.identity=identity(len(self.k))
        self.bytes=self.k.nbytes+self.v.nbytes
        self.pool=PrefixPool(self.bytes, max_leases=3)

    def test_shared_once_then_last_release_reclaims_accounted_bytes(self):
        a=self.pool.acquire(self.identity,self.k,self.v)
        b=self.pool.acquire(self.identity,self.k.copy(),self.v.copy())
        self.assertEqual(self.pool.payload_bytes,self.bytes)
        self.assertEqual(self.pool.live_count,2)
        actual=self.pool.attend((a,b),self.q,self.tk,self.tv,(2,9),tile=4)
        np.testing.assert_allclose(actual,dense_reference(self.q,self.k,self.v,self.tk,self.tv,(2,9)),
                                   atol=ATOL,rtol=RTOL)
        self.pool.cancel(a)
        self.assertEqual(self.pool.payload_bytes,self.bytes)
        with self.assertRaises(ValueError):
            self.pool.attend((a,b),self.q,self.tk,self.tv,(2,9))
        # The surviving lease still agrees with its independent oracle.
        got=self.pool.attend((b,),self.q[1:],self.tk[1:],self.tv[1:],(9,))
        np.testing.assert_allclose(got,actual[1:],atol=ATOL,rtol=RTOL)
        self.pool.release(b)
        self.assertEqual(self.pool.payload_bytes,0)
        self.assertEqual(self.pool.live_count,0)

    def test_identity_isolation_all_fields_and_capacity_refusal_atomic(self):
        a=self.pool.acquire(self.identity,self.k,self.v)
        for field,value in (("domain","scope-B"),("model","e"*64),("tokenizer","e"*64),
                            ("adapter","e"*64),("context_config","e"*64),
                            ("tokens",tuple(range(1,len(self.k)+1)))):
            foreign=replace(self.identity,**{field:value})
            with self.assertRaisesRegex(ValueError,"cap exceeded"):
                self.pool.acquire(foreign,self.k,self.v)
            self.assertEqual(self.pool.payload_bytes,self.bytes)
            self.assertEqual(self.pool.live_count,1)
        self.pool.release(a)

    def test_same_bytes_different_domain_never_shared_or_grouped(self):
        p=PrefixPool(self.bytes*2)
        a=p.acquire(self.identity,self.k,self.v)
        b=p.acquire(replace(self.identity,domain="scope-B"),self.k,self.v)
        self.assertEqual(p.payload_bytes,2*self.bytes)
        with self.assertRaisesRegex(ValueError,"mixed prefix identity"):
            p.attend((a,b),self.q,self.tk,self.tv,(3,3))
        p.close()
        self.assertEqual(p.payload_bytes,0)

    def test_mutated_prefix_rejected_and_owned_bytes_immutable(self):
        a=self.pool.acquire(self.identity,self.k,self.v)
        before=self.pool.attend((a,),self.q[:1],self.tk[:1],self.tv[:1],(3,))
        self.k[0,0]+=100
        self.v[0,0]+=100
        with self.assertRaisesRegex(ValueError,"conflicting prefix content"):
            self.pool.acquire(self.identity,self.k,self.v)
        np.testing.assert_array_equal(before,self.pool.attend((a,),self.q[:1],self.tk[:1],self.tv[:1],(3,)))
        self.pool.release(a)
        b=self.pool.acquire(self.identity,self.k,self.v)
        with self.assertRaises(ValueError):
            self.pool.attend((a,),self.q[:1],self.tk[:1],self.tv[:1],(3,))
        self.pool.release(b)

    def test_foreign_forged_duplicate_closed_and_count_bound(self):
        a,b,c=(self.pool.acquire(self.identity,self.k,self.v) for _ in range(3))
        with self.assertRaises(ValueError):
            self.pool.acquire(self.identity,self.k,self.v)
        for leases in ((a,a),(a,Lease())):
            with self.assertRaises(ValueError):
                self.pool.attend(leases,self.q,self.tk,self.tv,(3,3))
        foreign=PrefixPool(self.bytes)
        x=foreign.acquire(self.identity,self.k,self.v)
        with self.assertRaises(ValueError):
            self.pool.release(x)
        self.pool.close()
        self.assertEqual((self.pool.payload_bytes,self.pool.live_count),(0,0))
        with self.assertRaises(ValueError):
            self.pool.acquire(self.identity,self.k,self.v)
        with self.assertRaises(ValueError):
            self.pool.release(a)
        foreign.release(x)

    def test_empty_prefix_and_boolean_refusal(self):
        k=np.empty((0,16),dtype=np.float32)
        p=PrefixPool(0,max_leases=2)
        a=p.acquire(identity(0),k,k.copy())
        b=p.acquire(identity(0),k,k.copy())
        self.assertEqual(p.payload_bytes,0)
        got=p.attend((a,b),self.q,self.tk,self.tv,(2,9))
        np.testing.assert_allclose(got,dense_reference(self.q,k,k,self.tk,self.tv,(2,9)),
                                   atol=ATOL,rtol=RTOL)
        p.close()
        with self.assertRaises(ValueError):
            PrefixPool(True)
        with self.assertRaises(ValueError):
            replace(self.identity,tokens=(True,))


if __name__ == "__main__":
    unittest.main()
