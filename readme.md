Dev setup:

```
$ npm install
$ npm run tauri dev
```

Run `npm run games:refresh` before `npm run tauri dev` to prepare the Discord
game catalog for the History filter. A Tauri production build refreshes the
catalog through `npm run build` and embeds it in the executable. If Discord is
unavailable, builds reuse the last validated snapshot when one exists. The
desktop app filters activity offline.

## Tags and filters

Add `tagRules` and optional `historyTitleNormalizers` to `config.json`, then restart Trackme. Rules use the existing executable and title matcher syntax. A title rule needs an `exeBasename` scope. For example:

```json
{
  "tagRules": [
    { "name": "crpg", "matcher": "exe ends with 'bg3.exe'" },
    { "name": "messaging", "exeBasename": "Telegram.exe", "matcher": "title == 'Telegram'" },
    { "name": "blacklisted", "matcher": "exe ends with 'example.exe'" }
  ],
  "historyTitleNormalizers": [
    { "exeBasename": "Telegram.exe", "pattern": "^Telegram \\([0-9]+\\)$", "replacement": "Telegram" }
  ]
}
```

History accepts expressions such as `games AND crpg` and `(games OR productivity) AND NOT movies`. Use double quotes around tag names containing spaces. `NOT` binds before `AND`, and `AND` before `OR`.

**Blacklisted activity is recorded.** Daily and History hide it unless **Include blacklisted** is on. Existing `matchers` and `blacklist` entries still identify the same activities, but newly recorded matches are hidden instead of discarded. Time discarded by earlier versions cannot be recovered.

## CSV export

Choose **Export CSV** in Daily or History to download the loaded data. Both views
respect **Include blacklisted**. Times are UTC, end times are exclusive and
durations are in milliseconds.

- **Daily** exports one row per interval clipped to the selected day. The **Idle**
  switch controls idle rows. The file includes window titles, which can contain
  private information.
- **History** exports active time per application and day, week or month. It uses
  the selected range, applied tag filter and focused application. Applications
  grouped under “Other” in the chart get individual rows.

The files use UTF-8. An apostrophe prefixes names and titles that look like
spreadsheet formulas.
