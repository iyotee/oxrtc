# Reading what the builders write with onvif-zeep-async

`check_with_zeep.py` reads every file of `../fixtures/oxrtc_built/` (what
`built_fixtures.rs` pins the builders to) with the WSDL-driven, strict
deserializer of onvif-zeep-async 4.3.0 (zeep 4.3.3), the reader Home Assistant
uses: a missing required element, an element out of its WSDL sequence or an
unknown one is an error.

Last run (2026-12-15, Python 3.12.10, venv with `pip install onvif-zeep-async==4.3.0`,
Media2's WSDL fetched from `https://www.onvif.org/ver20/media/wsdl/media.wsdl`
because the package ships Device and Media only): **110 files, 110 ok**. The
first run read 104 of them and found five real defects, now fixed and pinned by
tests: `SetScopes` carries `Scopes` (not `ScopeItem`), Media's audio encoder
options nest their `Options`, the JPEG codec's options wrote an empty
element name when the model carried profiles, Media's video encoder options
must list JPEG, MPEG4, H264 in that order, and the service capabilities need
the groups of the service (`ProfileCapabilities` before `StreamingCapabilities`).

    python check_with_zeep.py ../fixtures/oxrtc_built https://www.onvif.org/ver20/media/wsdl/media.wsdl
