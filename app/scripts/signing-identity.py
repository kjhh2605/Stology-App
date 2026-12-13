#!/usr/bin/env python3
"""Select a valid Stology Developer ID; never silently fall back to ad-hoc signing."""
import os
import re
import subprocess
import sys


TEAM_ID = "B8Q8XMT6LP"


def select_identity(identities, requested=""):
    candidates = re.findall(
        rf'^\s*\d+\)\s+([0-9A-Fa-f]{{40}})\s+"(Developer ID Application: [^"\n]+ \({TEAM_ID}\))"\s*$',
        identities,
        re.MULTILINE,
    )
    if requested:
        candidates = [(digest, name) for digest, name in candidates
                      if requested.upper() == digest.upper() or requested == name]
    if not candidates:
        raise ValueError("사용 가능한 Stology Developer ID Application 인증서가 없습니다. "
                         "개인 키와 인증서 유효성, STOLOGY_SIGN_IDENTITY를 확인하세요. ad-hoc 서명은 사용하지 않습니다.")
    if len(candidates) != 1:
        raise ValueError("Stology 서명 인증서가 여러 개입니다. "
                         "STOLOGY_SIGN_IDENTITY에 사용할 인증서의 SHA-1을 지정하세요.")
    return candidates[0][0]


if __name__ == "__main__":
    try:
        identities = subprocess.check_output(["security", "find-identity", "-v", "-p", "codesigning"], text=True)
        print(select_identity(identities, os.environ.get("STOLOGY_SIGN_IDENTITY", "")))
    except (ValueError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
