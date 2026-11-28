# Contributing to the DTC dictionary

Thanks for helping out! Each fault code gets a short, plain-language
explanation, written by someone who has actually run into it. Here's how
to add one.

## Write it in your own words

This is the one thing that really matters. Describe the code the way
you'd explain it to a friend: what it points at, what you saw on the car,
what fixed it (if anything did).

Feel free to use whatever you like to work out what a code means:
diagnostic tools, manuals, the dealer, forum threads.

A trick that works well: read up on the code, close the tab, then write
what you understood.

## Sources

Add a line or two to `sources:` saying where your understanding came
from. Anything goes, for example:

- `"Personal diagnosis 2026-11"`: your own work on your own car
- `"Dealer visit 2026-10"`: what the workshop found and fixed
- a link to a forum thread (polestar-forum.com, xc40forum.com, …)
- a public standard (ISO 14229-1, SAE J2012) for the generic structure
  of a code

## Adding an entry

1. The first letter of the code is its category: B, C, P or U.
2. Create `docs/dtc-dictionary/<category>/<code>.yaml`, following the
   template in `README.md`.
3. Set `default_ecu` to the module that usually reports the code: the
   short name in front of it, e.g. `CEM` for `CEM-B171D57`. The names are
   listed in `cma::ecu`.
4. Write a one-line `title` and a longer `description`.
5. Fill in `sources:`.
6. Seen it on your own car? Add it under `seen_on:`, but leave your VIN
   out past the manufacturer prefix.

Not sure about something? Open the pull request anyway; a stub with a
question is fine.

## Same code, different module

Occasionally a code means something different depending on which module
reports it. Use `ecu_specific:` for those:

```yaml
code: C10C054
category: C
default_ecu: WAM
title: |
  Generic title that fits most ECUs
description: |
  Generic description.
ecu_specific:
  WAM:
    title: |
      WAM-specific title
    description: |
      WAM-specific description.
```

## License

Each file carries `license: CC-BY-SA-4.0`. By contributing you agree your
text can be shared under it, so only add text you wrote yourself.
