// @before: skip, rather than fail, when the token isn't set up on this machine.
if (!secrets.has("gitlab_token")) skip("no gitlab_token secret");
