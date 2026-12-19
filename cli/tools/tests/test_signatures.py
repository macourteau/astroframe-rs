"""The signature checks refuse what they are there to refuse.

Each one is shown a program with nothing wrong, where one can be made without a credential, and the
same program with one thing wrong. The messages are compared, so that a check is not credited with
what another one caught.
"""

import os
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[1]
US = "/C=CA/ST=Somewhere/L=Somewhere/O=Marc-Antoine Courteau/CN=Marc-Antoine Courteau"


def run(*command, **options):
    return subprocess.run(
        [str(c) for c in command], stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        encoding="utf-8", errors="replace", **options,
    )  # fmt: skip


def must(*command, **options):
    done = run(*command, **options)
    if done.returncode != 0:
        raise AssertionError(f"{command}: {done.stdout}")
    return done.stdout


def alter(program):
    """Change one byte in the middle."""
    content = bytearray(program.read_bytes())
    content[len(content) // 2] ^= 1
    program.write_bytes(content)


class Checks(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.scratch = Path(scratch.name)

    def refused(self, done, why):
        self.assertNotEqual(done.returncode, 0, done.stdout)
        self.assertIn(why, done.stdout)


# ---------------------------------------------------------------- Windows programs, anywhere


def windows_program():
    """The least that is a 64-bit Windows program: headers, and one section."""
    optional = struct.pack(
        "<HBBIIIIIQIIHHHHHHIIIIHHQQQQII", 0x20B, 0, 0, 512, 0, 0, 0x1000, 0x1000, 0x140000000,
        0x1000, 512, 6, 0, 0, 0, 6, 0, 0, 0x2000, 512, 0, 3, 0, 1 << 20, 4096, 1 << 20, 4096, 0, 16,
    ) + bytes(128)  # fmt: skip
    header = b"MZ".ljust(60, b"\0") + struct.pack("<I", 64)
    header += b"PE\0\0" + struct.pack("<HHIIIHH", 0x8664, 1, 0, 0, 0, len(optional), 0x22)
    section = struct.pack("<8sIIIIIIHHI", b".text", 512, 0x1000, 512, 512, 0, 0, 0, 0, 0x60000020)
    return (header + optional + section).ljust(512, b"\0") + b"\xc3" * 512


# Not skipped on Linux in CI, where a missing osslsigncode is a mistake.
@unittest.skipUnless(
    shutil.which("osslsigncode") or ("CI" in os.environ and sys.platform == "linux"),
    "needs osslsigncode",
)
class WindowsSignature(Checks):
    """An authority made here issues what Microsoft issues, with the same names."""

    def setUp(self):
        super().setUp()
        self.program = self.scratch / "astroframe.exe"
        self.program.write_bytes(windows_program())
        self.certificate("root", "/CN=Root", None, "basicConstraints=critical,CA:TRUE")
        self.issuer(
            "microsoft", "/C=US/O=Microsoft Corporation/CN=Microsoft ID Verified CS AOC CA 03"
        )
        self.leaf("us", US, "microsoft")
        self.leaf("clock", "/CN=Clock", "microsoft", "critical,timeStamping")

    def certificate(self, name, subject, issuer, *extensions):
        key = ["-newkey", "rsa:2048", "-nodes", "-keyout", f"{name}.key", "-out", f"{name}.pem"]
        signed = ["-CA", f"{issuer}.pem", "-CAkey", f"{issuer}.key"] if issuer else []
        options = [part for extension in extensions for part in ("-addext", extension)]
        must(
            "openssl", "req", "-x509", "-days", "2", "-subj", subject, *key, *signed, *options,
            cwd=self.scratch,
        )  # fmt: skip

    def issuer(self, name, subject):
        self.certificate(name, subject, "root", "basicConstraints=critical,CA:TRUE")

    def leaf(self, name, subject, issuer, use="codeSigning"):
        self.certificate(
            name, subject, issuer, "basicConstraints=critical,CA:FALSE", f"extendedKeyUsage={use}"
        )
        chain = [self.scratch / f"{n}.pem" for n in (name, issuer)]
        (self.scratch / f"{name}.chain").write_text("".join(c.read_text() for c in chain))

    def sign(self, name="us", timestamp=True):
        clock = ["-TSA-certs", "clock.chain", "-TSA-key", "clock.key"] if timestamp else []
        signed = self.scratch / f"signed-{name}.exe"
        must(
            "osslsigncode", "sign", "-certs", f"{name}.chain", "-key", f"{name}.key", "-h", "sha256",
            *clock, "-in", self.program, "-out", signed, cwd=self.scratch,
        )  # fmt: skip
        return signed

    def verify(self, *programs, root="root.pem"):
        environment = dict(os.environ)
        if root:
            environment["ROOT_CERTIFICATE"] = str(self.scratch / root)
        return run(TOOLS / "verify-windows.sh", *programs, env=environment)

    def test_ours_passes(self):
        done = self.verify(self.sign())
        self.assertEqual(done.returncode, 0, done.stdout)

    def test_unsigned(self):
        self.refused(self.verify(self.program), "it is not signed")

    def test_unsigned_after_one_that_is_signed(self):
        self.refused(self.verify(self.sign(), self.program), "it is not signed")

    def test_altered(self):
        signed = self.sign()
        content = bytearray(signed.read_bytes())
        content[700] ^= 1  # in the section
        signed.write_bytes(content)
        self.refused(self.verify(signed), "it was altered since")

    def test_our_names_under_another_root(self):
        """The whole chain is right but for the root: what a forger can make."""
        self.refused(self.verify(self.sign(), root=None), "another root vouches for it")

    def test_no_timestamp(self):
        self.refused(self.verify(self.sign(timestamp=False)), "it has no timestamp")

    def test_signed_by_somebody_else(self):
        for name, subject in [
            ("other", "/C=CA/O=Somebody Else/CN=Somebody Else"),
            ("organization", "/C=CA/O=Somebody Else/CN=Marc-Antoine Courteau"),
            ("longer", "/C=CA/O=Marc-Antoine Courteau/CN=Not Marc-Antoine Courteau"),
            ("comma", "/C=CA/CN=Marc-Antoine Courteau,O=Marc-Antoine Courteau,"),
        ]:
            with self.subTest(name):
                self.leaf(name, subject, "microsoft")
                self.refused(self.verify(self.sign(name)), "it is signed by")

    def test_issued_by_another_authority_of_the_root(self):
        self.issuer("authority", "/C=US/O=Microsoft Corporation/CN=Microsoft Something CA")
        self.leaf("elsewhere", US, "authority")
        self.refused(self.verify(self.sign("elsewhere")), "its certificate was issued by")


# ---------------------------------------------------------------- Windows programs, on Windows


@unittest.skipUnless(sys.platform == "win32", "needs Windows")
class WindowsItself(Checks):
    def verify(self, program):
        return run("pwsh", "-NoProfile", "-File", TOOLS / "verify-windows.ps1", program)

    def test_unsigned(self):
        program = self.scratch / "astroframe.exe"
        program.write_bytes(windows_program())
        self.refused(self.verify(program), "NotSigned")

    def test_signed_by_somebody_else_and_altered(self):
        program = self.scratch / "pwsh.exe"
        shutil.copy(shutil.which("pwsh"), program)
        self.refused(self.verify(program), "it is signed by")
        alter(program)
        self.refused(self.verify(program), "HashMismatch")


# ---------------------------------------------------------------- macOS programs


@unittest.skipUnless(sys.platform == "darwin", "needs macOS")
class MacSignature(Checks):
    def setUp(self):
        super().setUp()
        self.program = self.scratch / "astroframe"
        # Signed by Apple, and not as an application of a developer.
        shutil.copyfile("/bin/ls", self.program)
        self.program.chmod(0o755)

    def verify(self, *options, **changed):
        script = ["/bin/bash", TOOLS / "verify-macos.sh", *options, self.program]
        return run(*script, env={**os.environ, **changed})

    def test_unsigned(self):
        must("codesign", "--remove-signature", self.program)
        self.refused(self.verify(), "it is not signed, or it was altered")

    def test_altered(self):
        alter(self.program)
        self.refused(self.verify(), "it is not signed, or it was altered")

    def test_signed_by_somebody_else(self):
        self.refused(self.verify(), "it is not signed with the Developer ID")

    def self_made(self):
        """A certificate with our name in it, and the keychain that has it."""
        must(
            "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
            "-subj", "/O=Marc-Antoine Courteau/CN=Developer ID Application: Marc-Antoine Courteau (TEAM)",
            "-addext", "extendedKeyUsage=critical,codeSigning",
            "-addext", "keyUsage=critical,digitalSignature",
            "-keyout", "key.pem", "-out", "certificate.pem", cwd=self.scratch,
        )  # fmt: skip
        legacy = ["-legacy"] if "-legacy" in run("openssl", "pkcs12", "-help").stdout else []
        must(
            "openssl", "pkcs12", "-export", *legacy, "-inkey", "key.pem", "-in", "certificate.pem",
            "-out", "certificate.p12", "-passout", 'pass:a "b" \\c $d', cwd=self.scratch,
        )  # fmt: skip
        return self.scratch / "certificate.p12"

    def sign_with_it(self, *options):
        certificate = self.self_made()
        keychain = self.scratch / f"{len(list(self.scratch.iterdir()))}-{len(options)}.keychain-db"
        self.addCleanup(run, "security", "delete-keychain", keychain)
        must("security", "create-keychain", "-p", "x", keychain)
        must("security", "import", certificate, "-k", keychain, "-P", 'a "b" \\c $d', "-T",
             "/usr/bin/codesign")  # fmt: skip
        must("security", "set-key-partition-list", "-S", "apple-tool:,apple:,codesign:", "-s", "-k",
             "x", keychain)  # fmt: skip
        if os.environ.get("GITHUB_ACTIONS") == "true":
            # codesign there finds an identity only in the keychains that are searched, which
            # `sign-macos.sh` sees to for itself. Another machine's list is its user's.
            listed = must("security", "list-keychains", "-d", "user")
            searched = [line.strip().strip('"') for line in listed.splitlines()]
            must("security", "list-keychains", "-d", "user", "-s", keychain, *searched)
            self.addCleanup(run, "security", "list-keychains", "-d", "user", "-s", *searched)
        identity = must("security", "find-identity", "-p", "codesigning", keychain).split("1) ")[1]
        must("codesign", "--force", *options, "--keychain", keychain, "--sign",
             identity.split()[0], self.program)  # fmt: skip

    def test_a_self_made_certificate_with_our_name(self):
        self.sign_with_it("--options", "runtime")
        # It is whole, so nothing but whom it names can refuse it.
        must("codesign", "--verify", "--strict", self.program)
        self.refused(self.verify(), "it is not signed with the Developer ID")

    def test_what_else_a_signature_needs(self):
        """With any signer let through."""
        anybody = {"REQUIREMENT": 'identifier "astroframe"'}
        self.sign_with_it()
        self.refused(self.verify(**anybody), "the hardened runtime is off")
        self.sign_with_it("--options", "runtime")
        self.refused(self.verify(**anybody), "it has no secure timestamp")
        self.sign_with_it("--options", "runtime", "--timestamp")
        signed = self.verify("--not-notarized-yet", **anybody)
        self.assertEqual(signed.returncode, 0, signed.stdout)
        self.refused(self.verify(**anybody), "Gatekeeper rejects it")

    def sign(self, **changed):
        certificate = subprocess.run(
            ["base64", "-i", self.self_made()], stdout=subprocess.PIPE, check=True
        ).stdout.decode()
        secrets = {
            "MACOS_CERTIFICATE_P12_BASE64": certificate,
            "MACOS_CERTIFICATE_P12_PASSWORD": 'a "b" \\c $d',
            "APPLE_API_KEY_P8_BASE64": "c2VjcmV0",
            "APPLE_API_KEY_ID": "KEY",
            "APPLE_API_ISSUER_ID": "ISSUER",
            "APPLE_TEAM_ID": "TEAM",
            **changed,
        }
        # So that the script leaves the settings of the user's keychains alone, in CI too.
        environment = {k: v for k, v in os.environ.items() if k != "GITHUB_ACTIONS"}
        return run(
            "/bin/bash", TOOLS / "sign-macos.sh", self.program, env={**environment, **secrets}
        )

    def test_the_signing_machine_never_runs_the_program(self):
        script = (TOOLS / "sign-macos.sh").read_text()
        calls = [line for line in script.splitlines() if line.startswith('"$tools/verify-macos.sh"')]
        self.assertEqual(
            [call.split()[1] for call in calls], ["--not-notarized-yet", "--without-running"]
        )

    def test_signing_without_a_credential(self):
        for name in ("MACOS_CERTIFICATE_P12_BASE64", "APPLE_API_KEY_P8_BASE64", "APPLE_TEAM_ID"):
            with self.subTest(name):
                self.refused(self.sign(**{name: ""}), f"{name} is not set")

    def test_signing_with_a_wrong_password(self):
        done = self.sign(MACOS_CERTIFICATE_P12_PASSWORD="wrong")
        self.refused(done, "the certificate cannot be imported")

    def test_signing_with_a_self_made_certificate(self):
        done = self.sign()
        self.refused(done, "is not a valid Developer ID Application identity")
        self.assertNotIn('a "b"', done.stdout, "the password is in the log")


if __name__ == "__main__":
    unittest.main()
