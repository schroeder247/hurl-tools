/**
 * Whether an edit just finished typing `{{` (with or without the `}}` the editor
 * auto-closed), so the variable list should open. The editor asks the language
 * server on `{` itself, but not when auto-closing typed over the pair.
 */
export function opensVariable(lineBeforeCursor: string, inserted: string): boolean {
    return /^\{{1,2}\}{0,2}$/.test(inserted) && lineBeforeCursor.endsWith('{{') && !lineBeforeCursor.endsWith('{{{');
}
