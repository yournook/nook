import tempfile
import unittest
from pathlib import Path
from unittest import mock

from store import Store, StoreClosed


class StoreTest(unittest.TestCase):
    """The store keeps its records in a file."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "store.db"
        self.store = Store(self.path)

    def test_reads_what_was_written(self):
        self.store.put("a", 1)
        self.assertEqual(self.store.get("a"), 1)
        self.assertIsNone(self.store.get("b"))

    def test_refuses_to_write_when_closed(self):
        self.store.close()
        with self.assertRaises(StoreClosed):
            self.store.put("a", 1)

    @mock.patch("store.fsync")
    def test_syncs_each_write(self, fsync):
        for number in range(3):
            with self.subTest(number=number):
                self.store.put("a", number)
                self.assertEqual(fsync.call_count, number + 1)


class AsyncStoreTest(unittest.IsolatedAsyncioTestCase):
    """The same through its asynchronous methods."""

    async def asyncSetUp(self):
        self.store = await Store.connect(":memory:")

    async def test_waits_for_a_record(self):
        await self.store.aput("a", 1)
        self.assertEqual(await self.store.aget("a"), 1)


if __name__ == "__main__":
    unittest.main()
