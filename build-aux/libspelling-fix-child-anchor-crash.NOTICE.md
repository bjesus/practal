# Notice

`libspelling-fix-child-anchor-crash.patch` is a patch against libspelling 0.4.10
from [GNOME libspelling](https://gitlab.gnome.org/GNOME/libspelling), licensed
under the LGPL-2.1-or-later (see `libspelling-COPYING.LGPL-2.1`).

The patch was adapted for Practal to grow/clamp the text region when the buffer
is out of sync after a `GtkTextChildAnchor` insertion.
