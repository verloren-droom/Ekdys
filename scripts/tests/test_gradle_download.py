from pathlib import Path
import tempfile
import unittest

from scripts.checks.client import gradle_download_failed


class GradleDownloadTests(unittest.TestCase):
    def test_only_transient_wrapper_distribution_failures_are_retried(self):
        download = ('Exception in thread "main" java.io.IOException: '
                    'Server returned HTTP response code: 503 for URL: https://'
                    'github.com/gradle/gradle-distributions/releases/download/v9.5.0/gradle-9.5.0-bin.zip\n'
                    '\tat java.base/sun.net.www.protocol.http.HttpURLConnection.getInputStream0(HttpURLConnection.java:2034)\n'
                    '\tat org.gradle.wrapper.Download.downloadInternal(Download.java:58)\n')
        origin = download.replace('github.com/gradle/gradle-distributions/releases/download/v9.5.0',
                                  'downloads.gradle.org/distributions')
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / 'android-release.log'
            for record in (download, origin.replace('503', '502'), origin.replace('503', '429'),
                           'Received status code 429 from server',
                           "could not resolve plugin artifact 'com.android.application:com.android.application.gradle.plugin'"):
                with self.subTest(record=record):
                    log.write_text(record)
                    self.assertTrue(gradle_download_failed(log))
            for record in (download.replace('503', '403'), origin.replace('503', '404'),
                           download.replace('github.com', 'example.org'), download.splitlines()[0],
                           origin.replace('org.gradle.wrapper.Download', 'com.example.Other'),
                           'Verification of Gradle distribution failed!', 'Compilation failed'):
                with self.subTest(record=record):
                    log.write_text(record)
                    self.assertFalse(gradle_download_failed(log))
