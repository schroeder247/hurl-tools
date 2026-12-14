import * as fs from 'fs';
import * as path from 'path';

/** What the extension reads from a project's `.hurl/settings.json`. */
export interface ProjectSettings {
    profiles: string[];
    /** Secret names the project needs; their values live in each user's OS keychain. */
    requiredSecrets: string[];
}

const SECRET_NAME = /^[A-Za-z_][A-Za-z0-9_-]*$/;

/** True when `name` can be a Hurl variable and an environment variable suffix. */
export function isValidSecretName(name: string): boolean {
    return SECRET_NAME.test(name);
}

/** Parses settings JSON text; invalid or missing parts give empty lists. */
export function parseSettings(text: string): ProjectSettings {
    try {
        const json = JSON.parse(text) as { profiles?: Record<string, unknown>; variables?: { requiredSecrets?: unknown } };
        const required = Array.isArray(json.variables?.requiredSecrets) ? json.variables!.requiredSecrets : [];
        return {
            profiles: Object.keys(json.profiles ?? {}),
            requiredSecrets: required.filter((n): n is string => typeof n === 'string' && isValidSecretName(n))
        };
    } catch {
        return { profiles: [], requiredSecrets: [] };
    }
}

/** Reads `.hurl/settings.json` (or the older `hurl.settings.json`) under `root`. */
export function readSettings(root: string): ProjectSettings {
    for (const candidate of [path.join(root, '.hurl', 'settings.json'), path.join(root, 'hurl.settings.json')]) {
        try {
            return parseSettings(fs.readFileSync(candidate, 'utf8'));
        } catch {
            // Missing: try the next location.
        }
    }
    return { profiles: [], requiredSecrets: [] };
}

/** Environment that passes secrets to Hurl, which redacts their values in all output. */
export function secretEnv(secrets: Record<string, string>): Record<string, string> {
    const env: Record<string, string> = {};
    for (const [name, value] of Object.entries(secrets)) {
        if (isValidSecretName(name)) {
            env[`HURL_SECRET_${name}`] = value;
        }
    }
    return env;
}

/** Required secrets that have no stored value. */
export function missingSecrets(required: string[], stored: Record<string, string>): string[] {
    return required.filter((n) => !(n in stored));
}

/** Where to create a project: the folder itself, or a subfolder inside an existing repo. */
export function projectLocation(folder: string, subfolder: string | undefined): string {
    const sub = (subfolder ?? '').trim().replace(/^[\\/]+|[\\/]+$/g, '');
    return sub ? path.join(folder, sub) : folder;
}
