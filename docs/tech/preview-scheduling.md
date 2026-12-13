## Preview scheduling

Every edit state should have a monotonically increasing revision.

A developed result may only replace the current cached display when:

- it belongs to the current stable asset and selection generation
- it belongs to the currently open process-local image
- its revision matches the current edit revision
- its request sequence exactly matches the newest request

A typical interaction might be:

1. Revision 40 is displayed.
2. A slider creates revision 41.
3. A low-resolution revision 41 result is requested.
4. Another slider movement creates revision 42.
5. Revision 41 work is cancelled or ignored.
6. A low-resolution revision 42 result is displayed.
7. A full viewport-quality revision 42 result replaces it.
