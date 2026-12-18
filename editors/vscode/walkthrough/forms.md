# Forms, schemas and OpenAPI

**Edit as Form** shows headers, query parameters and form or
multipart bodies as rows. Every change is a normal edit of the
`.hurl` text, so **Undo** works and comments stay.

**Schemas** in `.hurl/schemas/` match requests by URL. They add:

- completion and checks for JSON bodies,
- a body snippet you fill in with `Tab`,
- types, choices and required marks in the form.

**Pull from OpenAPI/Swagger** reads a spec (file or URL) and
writes one `.hurl` file per operation plus its schemas. You
review the changes before they're applied, and **Sync** keeps
them up to date without touching requests you edited.
