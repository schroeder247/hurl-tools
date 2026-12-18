# The pipeline graph

As a project grows, it gets hard to see which request feeds which: a token captured in a
login, a value a script sets, a cookie, a shared variable from the workspace. The pipeline
graph draws it.

Open it with **Hurl: Show Request Pipeline and Data Flow**, or the graph icon in a `.hurl`
file's editor title.

![The pipeline graph for one file: workspace, project and file boxes, with values flowing into each request](../images/pipeline-graph.jpg)

## Reading it

- **Requests** run top to bottom in their file's box, coloured by their last result.
- **Inputs** sit in boxes for the [level](./workspaces.md) that defines them: the workspace,
  the project and the active profile. Each says where it comes from, such as `.env`,
  `settings` or `secret`. A variable no level defines is flagged **not defined**.
- **Lines** show data moving between requests:

  | Colour | Data |
  |---|---|
  | Blue | A capture from an earlier request |
  | Green | A value a hook script sets |
  | Orange | A cookie |
  | Grey, dashed | A file a hook runs with `hurl.run` |

- **Called files** appear beside the file, with their own requests. A loop shows once,
  marked as repeated.

The graph is quiet at rest: levels and called files start folded with a count, and labels
show on hover.

## Working with it

- **Hover** a value or a line to light up that value's whole path, from where it's defined
  to every request that reads it. **Click** to pin it.
- **Click** a request, a value or a file to open the line that defines it. Right-click for
  **Reveal in Explorer**.
- The **toolbar** switches what's drawn: **Data flow**, **Calls** and **Sources**, which
  levels to show, **Labels**, and **File** or **Workspace** scope. The **Profile** picker
  shows the graph as another profile would run it.
- **Copy as Mermaid** copies the graph as a Mermaid diagram for a README or a pull request.

![The graph beside the editor, with its toolbar](../images/14-graph-control.jpg)

::: tip
When a run fails, open the graph: the failed request is red, and hovering its inputs shows
which earlier request or level each one came from.
:::

For the full list of what a run reads and writes, and where it's kept, see
[How data flows](../DATA-FLOW.md).
