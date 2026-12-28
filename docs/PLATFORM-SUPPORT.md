# Platform support

| Platform | State |
|---|---|
| Windows 11 x64, processor with AVX2 | Works. Tested on one computer. |
| Dedicated graphics card over Vulkan | Works on an NVIDIA RTX 4080. AMD and Intel cards not tested. |
| Integrated graphics, or no card | Uses the processor |
| Windows 10 x64 | Not tested |
| Windows on Arm, processors without AVX2 | Not supported |
| macOS, Linux | Not started. `voxrilo-core` is portable; the shell and text insertion are not written. |

## Known limits on Windows

- Apps that run as administrator cannot be typed into. The text is offered for copying.
- Apps that do not describe their text field are refused unless
  `type_into_unverified_fields` is on, because a password field could not be recognized.
- Typed so far: a standard Windows text field, by the end-to-end tests.
- While typing along, words are never corrected afterwards.
- The buttons on the message card work with the mouse only.
