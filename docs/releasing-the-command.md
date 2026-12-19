# Releasing the `astroframe` command

For the maintainer. The library, the C interface and the command have one version and are released
together, each by a workflow of its own.
[`CLAUDE.md`](https://github.com/macourteau/astroframe-rs/blob/main/CLAUDE.md) says what to change to
raise it, and CI fails when one was left out. `cli/README.md` says which changes to the command are
breaking.

Raising `version` in `cli/Cargo.toml` on `main` releases the command, through
`.github/workflows/release-cli.yml`. The tag is `cli-v$version`.

Nothing is released unless the repository variable `CLI_RELEASE_ENABLED` is `true`:

```sh
gh variable set CLI_RELEASE_ENABLED --body true
```

While it is `true`, every push to `main` that changes `cli/Cargo.toml` releases the version in it if
crates.io does not have it, whatever the change was. Clearing the variable does not stop a run that
has started, or one that is resumed: cancel the run.

A version that was merged while the variable was not set is released by hand, from `main`:

```sh
gh workflow run release-cli.yml --ref main -f publish=true
```

## What a run does

| Step | Job | Leaves behind |
| --- | --- | --- |
| 1 | Wait until crates.io has the library of the same version, then package the crate with it | The files of the run |
| 2 | Build and test that package on six platforms | |
| 3 | Sign and notarize the macOS programs, sign the Windows ones, verify both | |
| 4 | Make the archives and packages, run the command from each, verify the signatures in the archives, compute `SHA256SUMS`, attest | Attestations, which are public |
| 5 | Put every file in a draft release | A draft, which only the maintainer sees |
| 6 | Publish the crate | **Cannot be undone** |
| 7 | Publish the draft | The release and its tag |
| 8 | Update the Homebrew tap, winget and the AUR, each in a job of its own | |

Anyone signed in to GitHub can download the files of a run for the 45 days it keeps them, the signed
programs of a trial included.

If step 1 fails because crates.io does not have the library, look at why `release.yml` did not
publish it. Once it has, re-run the failed job.

## The trial

Started by hand without `publish`, a run does steps 1 to 4 with the real credentials and stops. It
needs neither the variable nor a version that is not released yet:

```sh
gh workflow run release-cli.yml --ref main
```

It only works from `main`, because no other branch can use the credentials. Make one after changing
the workflow, a signing script or a credential. The run's `release` artifact holds what would
have been published. To look at it as a user gets it, download it with a browser, so that macOS and
Windows treat it as a download.

## Resuming a release that failed

Open the run and choose **Re-run failed jobs**. Every step first looks at whether it is done, so
nothing is uploaded, published or submitted twice. GitHub allows this for 30 days after the run
started, and the run keeps its files for 45.

Avoid **Re-run all jobs**, which makes GitHub drop the files of the run. The release still
completes: if the crate is not published, everything is built and signed again and the draft is
replaced; if it is, nothing is built and the run finishes from the draft.

| What the log says | What to do |
| --- | --- |
| `crates.io has no crate astroframe-cli` | It is the first release: see below |
| `packaging this commit does not give ... again` | The file is of another commit, or another version of Rust packaged it. Start a new run; the draft is replaced |
| `is not the package this release was built from`, or `was not published from the files of this run` | Another package took this version. Nothing of the run became public. Delete the draft and raise the version |
| `cli-v... is on ...` | The tag exists on another commit. Find out who made it before deleting it |
| `cargo published the crate and the index does not have it yet` | Wait a few minutes and re-run the failed job |
| The run was cancelled while it waited | A release was running, and a later run took its place. That one releases the version on `main`, so there is nothing to do. If the version was raised twice, the first of the two is never released |
| A notice that a channel was not updated | The notice says why. It is not a failure |

After 30 days, a run whose crate is not published is replaced by a new one. If the crate is
published, raise the version and delete the draft.

A failed step 8 leaves a complete release. Re-run its job, or leave it: the next release updates the
channel.

## The first release

crates.io accepts a new crate only from a person with a token, so the run stops at step 6, with its
draft complete. Then:

1. Create a token at <https://crates.io/settings/tokens> with the scope `publish-new`, and a short
   life.
2. Publish the run's own package, from the run's commit. This needs Python 3.11 or later and the
   Rust version that the workflow uses:

   ```sh
   gh run download RUN_ID --name crate --dir /tmp/astroframe-crate
   git switch --detach COMMIT
   read -rs CARGO_REGISTRY_TOKEN && export CARGO_REGISTRY_TOKEN
   python3 cli/tools/release.py crate /tmp/astroframe-crate/astroframe-cli-VERSION.crate
   ```

   The script packages the commit again and refuses to publish anything that differs from the file.
3. Revoke the token.
4. On crates.io, under the crate's settings, add a trusted publisher: owner `macourteau`, repository
   `astroframe-rs`, workflow `release-cli.yml`, environment `release`. The workflow publishes every
   later version without a stored token.
5. Choose **Re-run failed jobs**.

winget and the AUR take their first submission by hand too, once the release is public. This writes
the files for them, and the formula, from the published checksums:

```sh
python3 cli/tools/channels.py render VERSION DIR
```

Until a channel has the package, and until its secret below exists, step 8 leaves it alone.

## Credentials

They are secrets of three environments, which only `main` can use. The jobs that name one compile
nothing and never run the program. Set one with `gh secret set NAME --env ENVIRONMENT`, which asks for
the value or reads it from standard input, and then run the trial.

| Environment | Holds |
| --- | --- |
| `release-macos` | `MACOS_*` and `APPLE_*` |
| `release` | `AZURE_*`. Azure and crates.io trust this name |
| `release-channels` | `TAP_DEPLOY_KEY`, `WINGET_TOKEN` and `AUR_SSH_KEY` |

| Secret | What it is | To replace it |
| --- | --- | --- |
| `MACOS_CERTIFICATE_P12_BASE64` | The *Developer ID Application* certificate and its key, as a `.p12` in Base64 | Create a certificate at <https://developer.apple.com/account/resources/certificates>, export it from Keychain Access, and pipe `base64 -i FILE.p12` into `gh secret set` |
| `MACOS_CERTIFICATE_P12_PASSWORD` | The password of that `.p12`, in ASCII | Change it together with the certificate |
| `APPLE_API_KEY_P8_BASE64` | The App Store Connect API key that submits programs for notarization | Create a key with the *Developer* role at <https://appstoreconnect.apple.com/access/integrations/api>, and revoke the earlier one |
| `APPLE_API_KEY_ID`, `APPLE_API_ISSUER_ID` | The names of that key and of its issuer | They are shown beside the key |
| `APPLE_TEAM_ID` | The team that the certificate must be of | Only with the Apple account |
| `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_SUBSCRIPTION_ID` | The Entra identity that can sign with one certificate profile. They are not secret: the identity trusts the environment `release` of this repository, and there is no password | Create another app registration with a federated credential for the same subject and the role *Artifact Signing Certificate Profile Signer* on the profile, then delete the earlier one |
| `TAP_DEPLOY_KEY` | The private half of a deploy key of `macourteau/homebrew-tap` that can write | `ssh-keygen -t ed25519 -N '' -f tap`, then `gh repo deploy-key add tap.pub --repo macourteau/homebrew-tap --allow-write`, and delete the earlier key |
| `WINGET_TOKEN` | A classic token with the scope `public_repo`, of a GitHub account that owns a fork of `microsoft/winget-pkgs` and nothing else. Never the maintainer's own: it could write to this repository | Create one as that account, and delete the earlier one |
| `AUR_SSH_KEY` | The private half of a key that is used for the AUR alone | `ssh-keygen -t ed25519 -N '' -f aur`, and put `aur.pub` in the AUR account in place of the earlier one |

crates.io has no secret here. Its trusted publisher is tied to the name of the workflow file and of the
environment, so renaming either breaks publishing.

Microsoft's identity validation behind the certificate profile expires after a year, and signing stops
when it does. Renew it in the Azure portal.

## What to update by hand

Dependabot updates the actions, the Rust crates and the image of nFPM. It does not know these:

- jsign, with its checksum, in `cli/tools/sign-windows.sh`
- the checksums of Apple's two certificates in `cli/tools/sign-macos.sh`, which expire in 2031 and 2035
- Microsoft's root certificate in `cli/tools/`, which expires in 2045
- the SSH host keys of GitHub and the AUR in `cli/tools/channels.py`
- the manifest version of winget in `cli/packaging/winget/`
- the Rust version, as everywhere in this repository
