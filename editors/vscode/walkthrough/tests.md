# Requests are tests

Open the **Testing** view: every `.hurl` file is a test and every request in it a child test.

- Run a folder, a file, or a single request (earlier requests run first for their captures).
- Failed asserts show inline at the assert line.
- Right-click a folder in the Explorer and choose **Run Hurl Files in Folder**.

The same files run unchanged in CI with `hurl` or `hurl-tools run`.
