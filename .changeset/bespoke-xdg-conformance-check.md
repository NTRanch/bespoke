---
"bespoke": minor
---

Add the xdg_conformance_check tool (receipt xdg-conformance/1): run the XDG sandbox probe (xdg-standard/1 S5) against one member's installed binary and compare its writes against the card's paths block. Bespoke mirror of gunsmith 3314ee6 (item6b T5), with bespoke's named divergence: the card command is used verbatim (no resolve_invocation_command). Surface pin 19 -> 20.
