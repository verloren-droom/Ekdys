import unittest

from scripts.checks.runner_capacity import retryable


class RunnerCapacityTests(unittest.TestCase):
    def setUp(self):
        self.run_info = dict(id=5, event='push', path='.github/workflows/client.yml',
                             head_branch='main', head_sha='current', run_attempt=1, conclusion='failure')
        self.job = dict(id=7, conclusion='cancelled', runner_id=0, steps=[])
        self.page = dict(total_count=3, jobs=[self.job, dict(conclusion='success'), dict(conclusion='skipped')])
        self.notes = [
            dict(message='The job was not acquired by Runner of type hosted even after multiple attempts'),
            dict(message='Due to capacity constraints, jobs targeting macOS arm64 runners may experience longer queue times.'),
        ]
        self.responses = {
            'actions/runs/5/attempts/1/jobs?per_page=100': self.page,
            'check-runs/7/annotations': self.notes,
            'actions/runs/5': dict(run_attempt=1, status='completed', conclusion='failure'),
            'git/ref/heads/main': dict(object=dict(sha='current')),
        }

    def eligible(self, **changes):
        return retryable(self.run_info | changes, 'main', 2, self.responses.__getitem__)

    def test_only_current_push_checks_within_retry_budget(self):
        self.assertTrue(self.eligible())
        self.assertTrue(self.eligible(path='.github/workflows/ci.yml'))
        for change in [dict(event='pull_request'), dict(head_branch='v0.1.1'), dict(path='different.yml'),
                       dict(conclusion='cancelled'), dict(run_attempt=3), dict(head_sha='stale')]:
            with self.subTest(change=change):
                self.assertFalse(self.eligible(**change))
        self.assertFalse(retryable(self.run_info, 'main', 0, self.responses.__getitem__))

    def test_no_retry_after_assignment_or_for_unrelated_cancellations(self):
        for change in [dict(runner_id=1), dict(steps=[{}]), dict(conclusion='failure'), dict(conclusion='success')]:
            with self.subTest(change=change):
                self.page['jobs'][0] = self.job | change
                self.assertFalse(self.eligible())
        self.page['jobs'][0] = self.job
        self.notes.pop()
        self.assertFalse(self.eligible())

    def test_incomplete_mixed_or_already_retried_runs_are_left_alone(self):
        self.page['total_count'] += 1
        self.assertFalse(self.eligible())
        self.page['jobs'].append(self.job | dict(conclusion='failure'))
        self.assertFalse(self.eligible())
        self.page['jobs'][-1] = self.job | dict(id=8)
        self.responses['check-runs/8/annotations'] = self.notes
        self.assertTrue(self.eligible())
        self.responses['actions/runs/5']['run_attempt'] += 1
        self.assertFalse(self.eligible())
