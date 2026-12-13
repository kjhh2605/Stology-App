#!/usr/bin/env python3
"""Real Keychain relaunch/update checks with synthetic data; no microphone or network API calls.

Requires an unlocked login Keychain and the Stology Developer ID private key.
Signing uses Apple's timestamp service. Keychain authorization dialogs are disabled.
"""
import importlib.util
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import tempfile
import unittest
import uuid

APP = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("signing_identity", APP / "scripts/signing-identity.py")
signing = importlib.util.module_from_spec(spec)
spec.loader.exec_module(signing)


class IdentitySelectionTests(unittest.TestCase):
    first = "A" * 40
    second = "B" * 40
    name = f"Developer ID Application: Test ({signing.TEAM_ID})"

    def test_unrelated_identities_are_not_selected(self):
        listing = f'  1) {self.second} "Unrelated Local Signing"\n  2) {self.first} "{self.name}"\n'
        self.assertEqual(signing.select_identity(listing), self.first)

    def test_missing_or_other_team_is_rejected(self):
        for listing in ("0 valid identities found", f'1) {self.first} "Developer ID Application: Other (OTHERTEAM1)"'):
            with self.subTest(listing=listing), self.assertRaises(ValueError):
                signing.select_identity(listing)

    def test_ambiguous_certificate_requires_selection(self):
        listing = f'1) {self.first} "{self.name}"\n2) {self.second} "{self.name}"\n'
        with self.assertRaises(ValueError):
            signing.select_identity(listing)
        with self.assertRaises(ValueError):
            signing.select_identity(listing, self.name)
        self.assertEqual(signing.select_identity(listing, self.second.lower()), self.second)

    def test_explicit_identity_cannot_fall_back(self):
        listing = f'1) {self.first} "{self.name}"\n'
        for requested in ("-", self.second, "Unknown"):
            with self.subTest(requested=requested), self.assertRaises(ValueError):
                signing.select_identity(listing, requested)
        self.assertEqual(signing.select_identity(listing, self.name), self.first)


PROBE = r'''
#import "SpeechSettings.m"
int main(int argc, const char **argv) {
    @autoreleasepool {
        // Only the runner's fresh temporary account is ever touched.
        if (argc != 2 || ![profile() hasPrefix:NSTemporaryDirectory()]) return 2;
        if (SecKeychainSetUserInteractionAllowed(false) != errSecSuccess) return 3;
        NSString *operation = @(argv[1]);
        OSStatus status;
        BOOL ok = NO;
        if ([operation isEqualToString:@"create"]) {
            if (STSpeechReadKey(NULL) != errSecItemNotFound) return 4;
            status = saveKey(@"synthetic-update-key");
            ok = status == errSecSuccess;
        } else if ([operation isEqualToString:@"update"]) {
            status = saveKey(@"synthetic-updated-key");
            ok = status == errSecSuccess;
        } else if ([operation isEqualToString:@"delete"]) {
            status = SecItemDelete((__bridge CFDictionaryRef)keyQuery());
            ok = status == errSecSuccess;
        } else if ([operation isEqualToString:@"missing"]) {
            status = STSpeechReadKey(NULL);
            ok = status == errSecItemNotFound;
        } else {
            NSString *value = nil;
            status = STSpeechReadKey(&value);
            if ([operation isEqualToString:@"read"])
                ok = status == errSecSuccess && [value isEqualToString:@"synthetic-update-key"];
            else if ([operation isEqualToString:@"read-updated"])
                ok = status == errSecSuccess && [value isEqualToString:@"synthetic-updated-key"];
            else if ([operation isEqualToString:@"denied"])
                ok = status == errSecInteractionNotAllowed || status == errSecAuthFailed;
        }
        printf("build=%d operation=%s status=%d\n", BUILD_VARIANT, argv[1], (int)status);
        return ok ? 0 : 1;
    }
}
'''


class KeychainUpdateTests(unittest.TestCase):
    def command(self, *args, env=None):
        result = subprocess.run(args, env=env, capture_output=True, text=True, timeout=60)
        self.assertEqual(result.returncode, 0, f"{args[0]} failed:\n{result.stdout}\n{result.stderr}")
        return result.stdout + result.stderr

    def sign(self, bundle, env):
        self.command("bash", str(APP / "scripts/sign-app.sh"), str(bundle), env=env)

    def make_bundle(self, root, folder, identifier, variant, env):
        bundle = root / folder
        binaries = bundle / "Contents/MacOS"
        binaries.mkdir(parents=True)
        info = {"CFBundleIdentifier": identifier, "CFBundleName": "Stology Keychain Test",
                "CFBundleExecutable": "stology-local", "CFBundlePackageType": "APPL",
                "CFBundleVersion": str(variant), "CFBundleShortVersionString": f"0.0.{variant}"}
        (bundle / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
        executable = binaries / "stology-local"
        self.command("xcrun", "clang", "-fobjc-arc", "-Wno-deprecated-declarations", "-mmacosx-version-min=14.0",
                     f"-DBUILD_VARIANT={variant}", "-I", str(APP / "native/speech"), str(root / "probe.m"),
                     "-framework", "AppKit", "-framework", "Security", "-o", str(executable))
        for name in ("stology-core", "stology-extract"):
            shutil.copy2(executable, binaries / name)
        self.sign(bundle, env)
        return bundle

    def signature(self, bundle):
        output = self.command("codesign", "-d", "-vvv", "-r-", str(bundle))
        requirement = re.search(r"^designated => (.+)$", output, re.MULTILINE).group(1)
        digest = re.search(r"^CDHash=(.+)$", output, re.MULTILINE).group(1)
        self.assertIn("anchor apple generic", requirement)
        self.assertIn(signing.TEAM_ID, requirement)
        self.assertNotIn("cdhash", requirement)
        return requirement, digest

    def probe(self, bundle, operation, variant, env):
        output = self.command(str(bundle / "Contents/MacOS/stology-local"), operation, env=env)
        self.assertIn(f"build={variant} operation={operation}", output)
        print(output.strip(), flush=True)

    def test_relaunch_update_and_untrusted_apps(self):
        identity = self.command("python3", str(APP / "scripts/signing-identity.py")).strip()
        with tempfile.TemporaryDirectory(prefix="stology-keychain-update-") as directory:
            root = Path(directory)
            env = {**os.environ, "STOLOGY_DATA_DIR": directory, "STOLOGY_SIGN_IDENTITY": identity}
            identifier = f"app.stology.local.keychain-test.{uuid.uuid4().hex}"
            (root / "probe.m").write_text(PROBE)
            installed = self.make_bundle(root, "Installed.app", identifier, 1, env)
            incoming = self.make_bundle(root, "Incoming.app", identifier, 2, env)
            first_requirement, first_hash = self.signature(installed)
            next_requirement, next_hash = self.signature(incoming)
            self.assertNotEqual(first_hash, next_hash)
            self.assertEqual(first_requirement, next_requirement)
            self.command("codesign", "--verify", "--strict", "-R", "=" + first_requirement, str(incoming))

            created = False
            try:
                self.probe(installed, "create", 1, env)
                created = True
                self.probe(installed, "read", 1, env)
                self.probe(installed, "read", 1, env)  # A new process on every invocation.

                previous = root / "Previous.app"
                installed.rename(previous)
                incoming.rename(installed)  # Replace the bundle at the same install path.
                self.probe(installed, "read", 2, env)
                self.probe(installed, "read", 2, env)

                impostor = root / "Adhoc.app"
                shutil.copytree(installed, impostor)
                self.command("codesign", "--force", "--sign", "-", str(impostor))
                self.probe(impostor, "denied", 2, env)

                other = root / "Other.app"
                shutil.copytree(installed, other)
                plist = other / "Contents/Info.plist"
                info = plistlib.loads(plist.read_bytes())
                info["CFBundleIdentifier"] = identifier + ".other"
                plist.write_bytes(plistlib.dumps(info))
                self.sign(other, env)
                self.probe(other, "denied", 2, env)
                self.probe(installed, "read", 2, env)  # Denials must not change the trusted item.
                with self.subTest(operation="update after replacement"):
                    self.probe(installed, "update", 2, env)
                    self.probe(installed, "read-updated", 2, env)
                with self.subTest(operation="delete after replacement"):
                    self.probe(installed, "delete", 2, env)
                    created = False
                    self.probe(installed, "missing", 2, env)
            finally:
                if created:
                    self.command("security", "delete-generic-password",
                                 "-s", "app.stology.local.speech.openai", "-a", directory)


if __name__ == "__main__":
    unittest.main(verbosity=2)
