import unittest
from gpu_receipt import executed_tests_pass

NAMES = ('fixture', 'concurrent')
MARKERS = ('GPUQUAL concurrent.prepared_slots=3', 'GPUQUAL perf.gpu.run0.tokens=',
           'GPUQUAL result=PASS')
OWNERS = dict.fromkeys(MARKERS, "concurrent")
LOG = ('running 2 tests\ntest fixture ... ok\n'
       'test concurrent ... GPUQUAL concurrent.prepared_slots=3\n'
       'native diagnostic\nGPUQUAL perf.gpu.run0.tokens=8\nGPUQUAL result=PASS\nok\n'
       'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.23s\n')


class ReceiptTests(unittest.TestCase):
    def test_serial_nocapture_inline_and_split(self):
        self.assertTrue(executed_tests_pass(LOG, 0, NAMES, MARKERS, OWNERS))
        split = LOG.replace('test concurrent ... GPUQUAL', 'test concurrent ... \nGPUQUAL')
        self.assertTrue(executed_tests_pass(split, 0, NAMES, MARKERS, OWNERS))

    def test_exact_values(self):
        for before, after in [('result=PASS', 'result=PASS_WRONG'),
                              ('prepared_slots=3', 'prepared_slots=30'),
                              ('run0.tokens=8', 'run0.tokens=0'),
                              ('run0.tokens=8', 'run0.tokens=')]:
            self.assertFalse(executed_tests_pass(LOG.replace(before, after), 0, NAMES, MARKERS, OWNERS))

    def test_duplicates_and_substrings(self):
        for bad in (LOG.replace('GPUQUAL result=PASS', 'GPUQUAL result=PASS\nGPUQUAL result=FAIL'),
                    LOG.replace('GPUQUAL result=PASS', 'debug: GPUQUAL result=PASS'),
                    LOG.replace('test fixture ... ok', 'diagnostic test fixture ... ok'),
                    LOG.replace('test fixture ... ok', 'test fixture ... ok\ntest fixture ... ok')):
            self.assertFalse(executed_tests_pass(bad, 0, NAMES, MARKERS, OWNERS))

    def test_missing_slots_and_missing_completion(self):
        self.assertFalse(executed_tests_pass(LOG.replace('GPUQUAL concurrent.prepared_slots=3', ''), 0, NAMES, MARKERS, OWNERS))
        self.assertFalse(executed_tests_pass(LOG.replace('\nok\n', '\nFAILED\n'), 0, NAMES, MARKERS, OWNERS))
        self.assertFalse(executed_tests_pass(LOG.replace('\nok\n', '\n'), 0, NAMES, MARKERS, OWNERS))

    def test_wrong_test_cannot_supply_required_marker(self):
        wrong = LOG.replace('test fixture ... ok', 'test fixture ... GPUQUAL result=PASS\nok')
        wrong = wrong.replace('\nGPUQUAL result=PASS\nok\n', '\nok\n')
        self.assertFalse(executed_tests_pass(wrong, 0, NAMES, MARKERS, OWNERS))

    def test_owner_contract_must_cover_every_marker_and_known_test(self):
        for owners in ({}, dict.fromkeys(MARKERS, 'unknown'),
                       {**OWNERS, 'GPUQUAL extra=PASS': 'fixture'}):
            self.assertFalse(executed_tests_pass(LOG, 0, NAMES, MARKERS, owners))

    def test_summary_and_exit_required(self):
        self.assertFalse(executed_tests_pass(LOG, 1, NAMES, MARKERS, OWNERS))
        self.assertFalse(executed_tests_pass(LOG.replace('2 passed', '20 passed'), 0, NAMES, MARKERS, OWNERS))
        self.assertFalse(executed_tests_pass(LOG + LOG, 0, NAMES, MARKERS, OWNERS))
        self.assertFalse(executed_tests_pass(LOG.replace('0 ignored', '1 ignored'), 0, NAMES, MARKERS, OWNERS))


if __name__ == '__main__':
    unittest.main()
