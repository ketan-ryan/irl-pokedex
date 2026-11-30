import argparse
import json
import re
from pathlib import Path

import requests
from bs4 import BeautifulSoup

URL = 'https://bulbapedia.bulbagarden.net/wiki/List_of_Pok%C3%A9mon_with_gender_differences'
USER_AGENT = 'pokedex-personal-project/1.0 (hobby scraper; contact: you@example.com)'
CACHE = Path('.cache/bulbapedia_gender_differences.html')


def fetch() -> str:
    """One polite request, cached so re-runs don't hit Bulbapedia again."""
    if CACHE.exists():
        return CACHE.read_text(encoding='utf-8')
    CACHE.parent.mkdir(parents=True, exist_ok=True)
    resp = requests.get(URL, headers={'User-Agent': USER_AGENT}, timeout=30)
    resp.raise_for_status()
    resp.encoding = 'utf-8'
    CACHE.write_text(resp.text, encoding='utf-8')
    return resp.text


def scrape() -> list:
    """Return [(dex number, name)] for every row in the per-generation tables."""
    soup = BeautifulSoup(fetch(), 'html.parser')
    found = []
    for row in soup.select('table.roundy tr'):
        cells = row.find_all('td', recursive=False)
        if len(cells) < 2:
            continue
        number = cells[0].get_text(strip=True)
        if not re.fullmatch(r'\d{4}', number):  # skips the description rows and footers
            continue
        found.append((number, cells[1].get_text(' ', strip=True)))  # e.g. "Hisuian Sneasel"
    return found


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('json_path', nargs='?', default='pokedex.json')
    ap.add_argument('--out', help='write here instead of overwriting the input')
    ap.add_argument('--dry-run', action='store_true')
    args = ap.parse_args()

    with open(args.json_path, encoding='utf-8') as fp:
        data = json.load(fp)
    canon = {k.lower(): k for k in data}

    rows = scrape()
    print(f'Found {len(rows)} rows on the Bulbapedia page')
    if not rows:
        raise SystemExit('No rows parsed, the page layout may have changed.')

    changed = 0
    for number, name in rows:
        key = canon.get(name.lower())
        if key is None:
            print(f'! "{name}" (#{number}) not in pokedex.json')
            continue
        entry = data[key]
        if int(entry.get('number', number)) != int(number):
            print(f'! {key}: json number {entry["number"]} != Bulbapedia #{number}, skipped')
            continue
        old = entry.get('gender')
        if old == 'D':
            continue
        entry['gender'] = 'D'
        changed += 1
        print(f'{key}: {old} -> D')

    print(f'{changed} entries set to D')
    if args.dry_run:
        print('Dry run, nothing written.')
        return
    with open(args.out or args.json_path, 'w', encoding='utf-8') as fp:
        json.dump(data, fp, indent=4, ensure_ascii=False)
        fp.write('\n')
    print('Saved.')


if __name__ == '__main__':
    main()