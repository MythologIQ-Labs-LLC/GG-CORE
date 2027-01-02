"""Actual synthetic filesystem-boundary adversarial controls."""
import os
from pathlib import Path
import tempfile
import stat
from types import SimpleNamespace
import time
import unittest
from unittest.mock import patch

import collection_receipts as receipts
import evidence_io as io
import paired_custody as c


class EvidenceIOTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.dir = self.root / "evidence"
        self.dir.mkdir()
        self.file = self.dir / "input.json"
        self.raw = b'{"synthetic":true}'
        self.file.write_bytes(self.raw)
        self.pin = c.hash_bytes(self.raw)

    def make_collection(self):
        names = sorted(receipts.ROOT)
        for name in names:
            (self.dir / name).write_bytes(c.canonical({"synthetic_file": name}))
        self.file.unlink()
        written = {p.name: c.hash_bytes(p.read_bytes()) for p in self.dir.iterdir()}
        index = c.canonical(receipts.seal(self.dir, written))
        (self.dir / receipts.INDEX).write_bytes(index)
        return c.hash_bytes(index)

    def hardlink(self, target, link):
        try:
            os.link(target, link)
        except (OSError, NotImplementedError):
            self.skipTest("hard links unavailable on this filesystem")

    def symlink(self, link, target, directory=False):
        try:
            link.symlink_to(target, target_is_directory=directory)
        except (OSError, NotImplementedError):
            self.skipTest("symlinks unavailable on this host")

    def test_exact_pinned_read_limit_and_no_unneeded_open(self):
        self.assertEqual(c.pinned(self.file, self.pin), self.raw)
        self.assertEqual(io.read_file(self.file, len(self.raw)), self.raw)
        with patch("evidence_io.os.fdopen") as data_open:
            with self.assertRaisesRegex(ValueError, "file type or size"):
                io.read_file(self.file, len(self.raw)-1)
            data_open.assert_not_called()
        with self.assertRaisesRegex(ValueError, "size/digest mismatch"):
            c.pinned(self.file, "a"*64)

    def test_linked_input_refused_before_payload_read(self):
        other = self.root / "outside.json"
        other.write_bytes(self.raw)
        self.file.unlink()
        self.hardlink(other, self.file)
        with patch("evidence_io.os.fdopen") as data_open:
            with self.assertRaisesRegex(ValueError, "file type or size"):
                c.pinned(self.file, self.pin)
            data_open.assert_not_called()
        self.assertEqual(other.read_bytes(), self.raw)

    def test_collection_hardlink_including_index_same_bytes_is_rejected(self):
        pin = self.make_collection()
        self.assertEqual(len(receipts.snapshot(self.dir, pin)), 4)
        for name in ("collection.json", receipts.INDEX):
            with self.subTest(name=name):
                p = self.dir/name
                original = p.read_bytes()
                other = self.root/("outside-"+name)
                other.write_bytes(original)
                p.unlink()
                self.hardlink(other,p)
                with self.assertRaisesRegex(ValueError, "ordinary evidence file"):
                    receipts.snapshot(self.dir,pin)
                p.unlink()
                p.write_bytes(original)
                self.assertEqual(len(receipts.snapshot(self.dir,pin)),4)

    def test_ancestor_symlink_and_file_link_refused(self):
        alias = self.root / "alias"
        self.symlink(alias, self.dir, directory=True)
        with self.assertRaisesRegex(ValueError, "ordinary evidence directory"):
            c.pinned(alias/"input.json", self.pin)
        outside = self.root/"outside.json"
        outside.write_bytes(self.raw)
        self.file.unlink()
        self.symlink(self.file, outside)
        with self.assertRaisesRegex(ValueError, "file type or size"):
            c.pinned(self.file, self.pin)

    def test_basename_parent_traversal_and_windows_aliases(self):
        with io.DirectoryReader(self.dir) as reader:
            for name in ("../outside.json","/outside.json","C:input.json","NUL","CON.txt",
                         "input.json.","input.json ","x\\y","x\x00y"):
                with self.subTest(name=name), self.assertRaises(ValueError):
                    reader.read(name,1024)
        with self.assertRaisesRegex(ValueError,"parent traversal"):
            io.read_file(self.dir/".."/"input.json",1024)

    @unittest.skipUnless(io.anchored_available(), "requires descriptor-relative directory reader")
    def test_preopened_directory_cannot_be_redirected_by_path_replacement(self):
        old = self.root/"old"
        with io.DirectoryReader(self.dir) as reader:
            self.assertIsNotNone(reader.fd)
            self.dir.rename(old)
            self.dir.mkdir()
            (self.dir/"input.json").write_bytes(self.raw)
            with patch("evidence_io.os.fdopen") as data_open:
                with self.assertRaisesRegex(ValueError,"directory identity changed"):
                    reader.read("input.json",1024)
                data_open.assert_not_called()
        self.assertIsNone(reader.fd)

    @unittest.skipUnless(io.anchored_available(), "requires POSIX descriptor-relative reader")
    def test_raced_directory_swap_at_open_stays_anchored(self):
        real=os.open
        old=self.root/"old"
        with io.DirectoryReader(self.dir) as reader:
            def raced(path,flags,*args,**kwargs):
                self.assertEqual(kwargs.get("dir_fd"), reader.fd)
                self.dir.rename(old)
                self.dir.mkdir()
                (self.dir/"input.json").write_bytes(b"other")
                return real(path,flags,*args,**kwargs)
            with patch("evidence_io.os.open",side_effect=raced),patch("evidence_io.os.fdopen") as data_open:
                with self.assertRaisesRegex(ValueError,"directory identity changed"):
                    reader.read("input.json",1024)
                data_open.assert_not_called()
            self.assertEqual((old/"input.json").read_bytes(),self.raw)

    def test_portable_metadata_reparse_and_unknown_identity_rejected(self):
        row=dict(st_mode=stat.S_IFREG|0o600,st_nlink=1,st_ino=17,st_file_attributes=0)
        self.assertTrue(io.ordinary(SimpleNamespace(**row)))
        self.assertFalse(io.ordinary(SimpleNamespace(**(row|{"st_file_attributes":0x400}))))
        self.assertFalse(io.ordinary(SimpleNamespace(**(row|{"st_ino":0}))))
        d=row|{"st_mode":stat.S_IFDIR|0o700,"st_nlink":2}
        self.assertTrue(io.ordinary(SimpleNamespace(**d),directory=True))
        self.assertFalse(io.ordinary(SimpleNamespace(**(d|{"st_file_attributes":0x400})),directory=True))

    @unittest.skipUnless(io.anchored_available() and hasattr(os,"mkfifo"), "requires POSIX FIFO")
    def test_raced_regular_to_fifo_never_blocks_or_reads(self):
        real = os.open
        with io.DirectoryReader(self.dir) as reader:
            def raced(path, flags, *args, **kwargs):
                self.assertEqual(path,"input.json")
                self.assertEqual(kwargs.get("dir_fd"), reader.fd)
                # Refuse to run the injection if a mutation removes NONBLOCK.
                self.assertTrue(flags & os.O_NONBLOCK)
                self.file.unlink()
                os.mkfifo(self.file)
                return real(path,flags,*args,**kwargs)
            with patch("evidence_io.os.open",side_effect=raced), patch("evidence_io.os.fdopen") as data_open:
                with self.assertRaisesRegex(ValueError,"file identity changed"):
                    reader.read("input.json",1024)
                data_open.assert_not_called()

    @unittest.skipUnless(io.anchored_available(), "requires POSIX descriptor-relative reader")
    def test_raced_file_to_symlink_never_reads_target(self):
        other=self.root/"outside.json"
        other.write_bytes(self.raw)
        real=os.open
        with io.DirectoryReader(self.dir) as reader:
            def raced(path,flags,*args,**kwargs):
                self.assertTrue(flags & os.O_NOFOLLOW)
                self.file.unlink()
                self.symlink(self.file,other)
                return real(path,flags,*args,**kwargs)
            with patch("evidence_io.os.open",side_effect=raced),patch("evidence_io.os.fdopen") as data_open:
                with self.assertRaises(OSError):
                    reader.read("input.json",1024)
                data_open.assert_not_called()

    @unittest.skipUnless(io.anchored_available(), "requires POSIX descriptor-relative reader")
    def test_link_created_after_open_refused_pre_read(self):
        real=os.open
        extra=self.root/"late-link"
        # Check hardlink support before the open wrapper so a skipped test
        # cannot leak a descriptor.
        self.hardlink(self.file,extra)
        extra.unlink()
        with io.DirectoryReader(self.dir) as reader:
            def raced(path,flags,*args,**kwargs):
                fd=real(path,flags,*args,**kwargs)
                try:
                    os.link(self.file,extra)
                except BaseException:
                    os.close(fd)
                    raise
                return fd
            with patch("evidence_io.os.open",side_effect=raced),patch("evidence_io.os.fdopen") as data_open:
                with self.assertRaisesRegex(ValueError,"file identity changed"):
                    reader.read("input.json",1024)
                data_open.assert_not_called()

    def test_file_changed_during_read_same_size_rejected(self):
        real=os.fdopen
        outer=self
        class Stream:
            def __init__(self,*args,**kwargs):
                self.inner=real(*args,**kwargs)
            def __enter__(self): return self
            def __exit__(self,*exc): self.inner.close()
            def read(self,n):
                data=self.inner.read(n)
                time.sleep(.005)
                outer.file.write_bytes(b"X"*len(data))
                return data
        with io.DirectoryReader(self.dir) as reader:
            with patch("evidence_io.os.fdopen",Stream):
                with self.assertRaisesRegex(ValueError,"changed during read"):
                    reader.read("input.json",1024)

    def test_earlier_identical_path_replacement_before_snapshot_end(self):
        pin=self.make_collection()
        original=io.DirectoryReader.read
        reader_ids=set()
        def read(reader,name,limit):
            reader_ids.add(id(reader))
            data=original(reader,name,limit)
            if name=="result.json":
                target=self.dir/"collection.json"
                replacement=self.dir/"new"
                replacement.write_bytes(target.read_bytes())
                os.replace(replacement,target)
            return data
        with patch.object(io.DirectoryReader,"read",read):
            with self.assertRaisesRegex(ValueError,"file changed after read"):
                receipts.snapshot(self.dir,pin)
        # Whole verification used one reader, not a new anchor each file.
        self.assertEqual(len(reader_ids),1)

    def test_portable_fallback_ordinary_and_identity_refusals(self):
        with patch("evidence_io.anchored_available",return_value=False):
            with io.DirectoryReader(self.dir) as reader:
                self.assertIsNone(reader.fd)
                self.assertEqual(reader.read("input.json",1024),self.raw)
                target=self.dir/"input.json"
                replacement=self.dir/"new"
                replacement.write_bytes(self.raw)
                os.replace(replacement,target)
                with self.assertRaisesRegex(ValueError,"file changed after read"):
                    reader.verify_readback()
            self.assertEqual(c.pinned(self.file,self.pin),self.raw)
            other=self.root/"outside"
            self.hardlink(self.file,other)
            with self.assertRaisesRegex(ValueError,"file type or size"):
                c.pinned(self.file,self.pin)

    def test_seal_refuses_roster_drift_after_read(self):
        for name in receipts.ROOT:
            (self.dir/name).write_bytes(c.canonical({"name":name}))
        self.file.unlink()
        written={p.name:c.hash_bytes(p.read_bytes()) for p in self.dir.iterdir()}
        original=io.DirectoryReader.read
        def read(reader,name,limit):
            data=original(reader,name,limit)
            if name=="result.json":
                (self.dir/"orphan").write_bytes(b"synthetic")
            return data
        with patch.object(io.DirectoryReader,"read",read):
            with self.assertRaisesRegex(ValueError,"unexpected or excessive"):
                receipts.seal(self.dir,written)


if __name__=="__main__":
    unittest.main()
