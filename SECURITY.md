# Security policy

## Reporting a vulnerability

Report a vulnerability privately, through
[GitHub's private vulnerability reporting](https://github.com/jjjjjunhyung/google-play-billing/security/advisories/new),
not in a public issue. Say what goes wrong and how to bring it about, with the
version of the crate and the features you build it with.

Reports that matter most here:

- a purchase token, a refund token, an access token or a key that shows up in
  an error, a log line, a span or `Debug` output;
- a push that `PushVerifier` accepts though Google did not sign its token for
  the audience and the service account the verifier was built with;
- a value that makes the client send a request to another path or host than
  the one the method names;
- a request the client sends more than once when it was asked once.

## Supported versions

A fix comes out in a new release of the latest minor version, which is 1.0, and
the advisory names the versions it affects. For 0.3 and the versions before it
there are no fixes: move to 1.0. The [changelog](CHANGELOG.md) says what changed.
