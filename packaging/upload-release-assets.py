#!/usr/bin/env python3
import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request
import uuid


def setting(name):
    value = os.environ.get(name, "")
    if not value:
        sys.exit(f"{name} must be set")
    return value


class Releases:
    def __init__(self):
        self.repository = (
            f"{setting('GITEA_API').rstrip('/')}/repos/{setting('GITEA_REPOSITORY')}"
        )
        self.token = setting("GITEA_TOKEN")
        self.tag = setting("RELEASE_TAG")

    def call(self, method, path, body=None, content_type=None):
        headers = {"Authorization": f"token {self.token}", "Accept": "application/json"}
        if content_type:
            headers["Content-Type"] = content_type
        request = urllib.request.Request(
            self.repository + path, data=body, method=method, headers=headers
        )
        with urllib.request.urlopen(request) as response:
            payload = response.read()
        return json.loads(payload) if payload else None

    def find(self):
        try:
            return self.call("GET", f"/releases/tags/{urllib.parse.quote(self.tag, safe='')}")
        except urllib.error.HTTPError as error:
            if error.code == 404:
                return None
            raise

    def find_or_create(self):
        release = self.find()
        if release:
            return release
        body = json.dumps({"tag_name": self.tag, "name": self.tag}).encode()
        try:
            return self.call("POST", "/releases", body, "application/json")
        except urllib.error.HTTPError:
            release = self.find()
            if release:
                return release
            raise

    def upload(self, release, path):
        name = os.path.basename(path)
        for asset in release.get("assets") or []:
            if asset["name"] == name:
                self.call("DELETE", f"/releases/{release['id']}/assets/{asset['id']}")
        boundary = uuid.uuid4().hex
        with open(path, "rb") as file:
            content = file.read()
        body = (
            f"--{boundary}\r\n"
            f'Content-Disposition: form-data; name="attachment"; filename="{name}"\r\n'
            "Content-Type: application/octet-stream\r\n\r\n"
        ).encode() + content + f"\r\n--{boundary}--\r\n".encode()
        self.call(
            "POST",
            f"/releases/{release['id']}/assets?name={urllib.parse.quote(name, safe='')}",
            body,
            f"multipart/form-data; boundary={boundary}",
        )
        print(f"uploaded {name}")


def main():
    files = sys.argv[1:]
    if not files:
        sys.exit("usage: upload-release-assets.py <file>...")
    releases = Releases()
    release = releases.find_or_create()
    for path in files:
        releases.upload(release, path)


if __name__ == "__main__":
    main()
