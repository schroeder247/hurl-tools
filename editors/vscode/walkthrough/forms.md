# Fill requests in a form

Writing Hurl is quick, but sometimes a form is quicker. Put the cursor in a request and run
**Hurl: Edit Request as Form**, or click **Edit as Form** above a `[Query]`, `[Form]` or
`[Multipart]` section.

```hurl
POST {{host}}/users
Authorization: Bearer {{token}}
[Multipart]
name: Ada Lovelace
role: admin
avatar: file,data/ada.png; image/png
```

- **Headers**, **Query parameters** and the **Body** (form or multipart) are rows you edit.
  Multipart rows can be text or a file, with a file picker and a content type.
- The form edits the `.hurl` file as you type, one line at a time: **Undo** works in the
  editor, comments stay, and changes you type in the file show in the form at once.
- The form follows your cursor from request to request. **Send** runs the request.
- With a schema in `.hurl/schemas` that matches the request, the form shows each field's
  type and description, marks required fields, offers choices as drop-downs, and lists the
  fields you haven't added yet.
- With a JSON schema, **Insert JSON body** writes the body as a snippet: press **Tab** to
  move from field to field, with completion at each one.
