#!/usr/bin/env node
// Checks the wiki in wiki/ before it's published: every link to another wiki page names a
// page that exists, and every #anchor names a heading on that page (slugged the way GitHub
// slugs them). Links to the web are not fetched.
//
//   node scripts/check-wiki.mjs [wiki-dir]

import fs from 'node:fs'
import path from 'node:path'

const dir = process.argv[2] || 'wiki'
const files = fs.readdirSync(dir).filter((f) => f.endsWith('.md'))
const pages = new Map(files.map((f) => [f.replace(/\.md$/, ''), fs.readFileSync(path.join(dir, f), 'utf8')]))

if (!pages.has('Home')) {
  console.error(`${dir}/Home.md is missing: the wiki needs a home page.`)
  process.exit(1)
}

// Lines outside fenced code blocks.
function prose(md) {
  const out = []
  let fence = null
  for (const line of md.split('\n')) {
    const f = line.match(/^\s*(`{3,}|~{3,})/)
    if (f) {
      if (!fence) fence = f[1]
      else if (line.trim().startsWith(fence)) fence = null
      continue
    }
    if (!fence) out.push(line)
  }
  return out
}

const slug = (heading) =>
  heading
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/<[^>]+>/g, '')
    .replace(/[`*]/g, '')
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s_-]/gu, '')
    .replace(/\s/g, '-')

const anchors = new Map()
for (const [name, md] of pages) {
  const seen = new Map()
  const set = new Set()
  for (const line of prose(md)) {
    const h = line.match(/^#{1,6}\s+(.*)$/)
    if (!h) continue
    let s = slug(h[1])
    const n = seen.get(s) || 0
    seen.set(s, n + 1)
    if (n) s = `${s}-${n}`
    set.add(s)
  }
  anchors.set(name, set)
}

// Links to the user guide must name a page in docs/ and, with #anchor, one of its headings
// (slugged the way VitePress slugs them), so the wiki breaks loudly when the guide moves.
const SITE = 'https://schroeder247.github.io/hurl-tools/'
const DOCS = path.join(path.dirname(path.resolve(dir)), 'docs')
const vpSlug = (heading) =>
  heading
    .replace(/\{#[^}]+\}\s*$/, '')
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/<[^>]+>/g, '')
    .replace(/[`*_]/g, '')
    .trim()
    .normalize('NFKD')
    .replace(/[\u0300-\u036F]/g, '')
    .replace(/[\s~`!@#$%^&*()\-_+=[\]{}|\\;:"'“”‘’<>,.?/]+/g, '-')
    .replace(/-{2,}/g, '-')
    .replace(/^-+|-+$/g, '')
    .replace(/^(\d)/, '_$1')
    .toLowerCase()

function checkSiteLink(target) {
  const [page, hash] = target.slice(SITE.length).split('#')
  const file = path.join(DOCS, page === '' ? 'index.md' : `${page.replace(/\/$/, '/index')}.md`)
  if (!fs.existsSync(file)) return `the guide has no page "${page}" (looked for ${path.relative(process.cwd(), file)})`
  if (!hash) return null
  const headings = prose(fs.readFileSync(file, 'utf8'))
    .map((l) => l.match(/^#{1,6}\s+(.*)$/))
    .filter(Boolean)
    .map((h) => h[1].match(/\{#([^}]+)\}\s*$/)?.[1] ?? vpSlug(h[1]))
  return headings.includes(hash) ? null : `the guide's "${page}" has no heading "#${hash}"`
}

const problems = []
for (const [name, md] of pages) {
  prose(md).forEach((line, i) => {
    for (const m of line.replace(/`[^`]*`/g, '').matchAll(/\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g)) {
      const target = m[1]
      if (target.startsWith(SITE) && fs.existsSync(DOCS)) {
        const problem = checkSiteLink(target)
        if (problem) problems.push(`${dir}/${name}.md:${i + 1}: ${problem}`)
        continue
      }
      if (/^[a-z][a-z0-9+.-]*:/i.test(target)) continue // https:, mailto:...
      const [page, hash] = target.split('#')
      const to = page || name
      const where = `${dir}/${name}.md:${i + 1}`
      if (page.includes('/') || page.endsWith('.md')) {
        problems.push(`${where}: link wiki pages by name, like [text](Page-Name), not "${target}"`)
      } else if (!pages.has(to)) {
        problems.push(`${where}: no wiki page "${to}"`)
      } else if (hash && !anchors.get(to).has(hash)) {
        problems.push(`${where}: no heading "#${hash}" on ${to}`)
      }
    }
  })
}

if (problems.length) {
  console.error(problems.join('\n'))
  process.exit(1)
}
console.log(`Wiki OK: ${pages.size} pages, every link resolves.`)
