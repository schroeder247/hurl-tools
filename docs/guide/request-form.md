# Request form

The request form shows the request under your cursor as rows you edit: headers, query
parameters, and a form or multipart body. It is a second way to edit the same text. The
`.hurl` file stays the source of truth, and nothing in the form is saved anywhere else.

![The request form beside a .hurl file, with fields from a multipart schema](../images/request-form.jpg)

## Opening it

- Click **Edit as Form** above a `[Query]`, `[Form]` or `[Multipart]` section.
- Or put the cursor in any request and run **Hurl: Edit Request as Form** (Command
  Palette, or the editor's right-click **Hurl** menu).

The form opens beside the editor and **follows the cursor**: click into another request
and the form switches to it. **Send** runs the request shown.

## What it edits

| Card | Hurl it writes |
|---|---|
| Headers | `Name: value` lines right under the request line |
| Query parameters | a `[Query]` section |
| Body: Form | a `[Form]` section (`application/x-www-form-urlencoded`) |
| Body: Multipart | a `[Multipart]` section; rows are **Text** or **File** (`name: file,path; type`) |

- **Add** starts a new row. It is written to the file once it has a name.
- Removing the last row of a section removes the section header too.
- Switching the body between **Form** and **Multipart** renames the section. A body with
  file rows can't become a form; remove the files first.
- The folder button on a file row picks a file and writes its path relative to the `.hurl`
  file, which is where Hurl looks for it.
- A request with a JSON, XML or text body shows a note instead: edit those bodies in the
  text, where completion and schema checks work.

## Two-way sync

Every change in the form is one small edit of the document, made as you type:

- **Undo** and **Redo** in the editor undo form changes, and the file shows as modified
  until you save, like any other typing.
- Only the line you changed is rewritten. Comments, blank lines, other sections and the
  long section names (`[FormParams]`, `[MultipartFormData]`) are kept.
- Typing in the `.hurl` file updates the form at once.
- Values are escaped the way Hurl reads them: `#` becomes `\#`, a line break `\n`, and
  `{{variables}}` stay as written. Value fields suggest the variables the file uses.

## Schemas

When a schema in `.hurl/schemas/` matches the request (by `x-url`, `x-method` and
`x-content-type`, or synced from OpenAPI), the form uses it:

- each field shows its type, format and description,
- required fields get a red `*`,
- `enum` and `boolean` fields become drop-downs,
- fields you haven't written yet show as **+ name** chips; click one to add it with its
  first choice or default,
- a field the schema doesn't allow (`additionalProperties: false`) gets a warning.

Query parameters come from the synced OpenAPI operation the same way.

For a request with no body and a matching **JSON** schema, **Insert JSON body** writes the
schema's snippet into the editor. Press **Tab** to step from field to field; completion
and enum choices work at each stop. See [Schemas in the editor](./schemas.md).

## Settings

| Setting | Default | Effect |
|---|---|---|
| `hurl.form.codeLens` | `true` | Show **Edit as Form** above form sections |
| `hurl.codeLens.enabled` | `true` | Turns every Hurl lens off |
