// Copies the codicon font into media/ so webviews can load it (VS Code's own icon set).
const fs = require('fs');
const path = require('path');
const from = path.join(__dirname, '..', 'node_modules', '@vscode', 'codicons', 'dist');
const to = path.join(__dirname, '..', 'media', 'codicons');
fs.mkdirSync(to, { recursive: true });
for (const f of ['codicon.css', 'codicon.ttf']) {
    fs.copyFileSync(path.join(from, f), path.join(to, f));
}
