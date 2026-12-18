---
layout: home

hero:
  name: Hurl for VS Code
  text: API testing that lives in your repo
  tagline: Write requests as plain-text .hurl files, send them with Ctrl+Enter, run them as tests, and run the same files in CI. Open source, no account, nothing else to install.
  image:
    src: /hero.jpg
    alt: VS Code with the Hurl sidebar, a .hurl file with pass marks on each request, and the response viewer
  actions:
    - theme: brand
      text: Get started
      link: /guide/getting-started
    - theme: alt
      text: Your first request in 2 minutes
      link: /guide/getting-started#send-your-first-request
    - theme: alt
      text: GitHub
      link: https://github.com/schroeder247/hurl-tools

features:
  - icon: ⚡
    title: Send from the editor
    details: Send, Run to here, Debug and Copy as cURL sit above every request. Results show inline, and the response opens beside your file.
    link: /guide/requests
  - icon: 🧪
    title: Requests are tests
    details: Every file and request shows in Test Explorer. Failed asserts land in Problems on the exact line, and the debugger steps through requests.
    link: /guide/testing
  - icon: 🗂️
    title: Workspaces, projects, profiles
    details: Nested .hurl/ folders inherit settings and variables. Switch dev, staging and prod from the status bar. Secrets stay in the OS keychain.
    link: /guide/workspaces
  - icon: 🧩
    title: Scripts when you need them
    details: JavaScript hooks before and after a request, with typed IntelliSense, breakpoints, loops, retries and skips. The .hurl files stay plain Hurl.
    link: /guide/scripts
  - icon: 🔄
    title: Synced from OpenAPI
    details: Pull an OpenAPI or Swagger description into one request per endpoint, with body schemas for completion and checks. Re-sync keeps your edits.
    link: /guide/api-sync
  - icon: 🚀
    title: Same files in CI
    details: hurl-tools run runs the project exactly like the editor, with JUnit, HTML and TAP reports. Hurl Add CI Workflow writes the pipeline for you.
    link: /guide/cli-ci
---
