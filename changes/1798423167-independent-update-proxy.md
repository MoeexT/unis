---
kind: fix
area: ui
---

GitHub download acceleration and the network proxy are now separate settings that can be used together: the acceleration route chooses the download address, while the proxy chooses how that address is reached. Leaving the proxy empty falls back to HTTP_PROXY / HTTPS_PROXY, and older proxy values stored in the route field migrate automatically.
