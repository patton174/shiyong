# Third-Party Notices

The complete dependency inventory and the original license texts collected for
the Windows release are provided in `licenses/DEPENDENCY-LICENSES.txt`. The
release script regenerates that file from the locked Rust and frontend
dependency graphs and fails when a dependency has no license evidence.

## BlockNote 0.52.1

The structured content editor uses the unmodified `@blocknote/core`,
`@blocknote/react`, and `@blocknote/mantine` packages under the Mozilla Public
License 2.0. Shiyong does not include the separately licensed BlockNote XL
packages.

- Project: https://github.com/TypeCellOS/BlockNote
- License: Mozilla Public License 2.0, reproduced in
  `licenses/DEPENDENCY-LICENSES.txt`
- Covered source code:
  - https://registry.npmjs.org/@blocknote/core/-/core-0.52.1.tgz
  - https://registry.npmjs.org/@blocknote/react/-/react-0.52.1.tgz
  - https://registry.npmjs.org/@blocknote/mantine/-/mantine-0.52.1.tgz

## sqlite-vec 0.1.9

The local semantic index statically links sqlite-vec under the MIT license.

- Project: https://github.com/asg017/sqlite-vec
- License: `licenses/sqlite-vec-MIT.txt`
- Copyright (c) 2024 Alex Garcia

## Slint 1.17.1

The native desktop prototype uses Slint under the Slint Royalty-free Desktop,
Mobile, and Web Applications License 2.0. The application's top-level “关于”
screen contains the official `AboutSlint` widget required by that license.

- Project: https://slint.dev/
- License: `licenses/Slint-Royalty-free-2.0.md`

## IAccessible2 AccessibleText interface definition

The Windows IA2 compatibility module contains a Rust ABI declaration derived
from `api/AccessibleText.idl` in the LinuxA11y IAccessible2 project.

- Source: https://github.com/LinuxA11y/IAccessible2/blob/master/api/AccessibleText.idl
- Source blob: `6b10e24230e042d805fe5b6ee26d4f9037f25dc9`

Copyright (c) 2007, 2013 Linux Foundation  
Copyright (c) 2006 IBM Corporation  
Copyright (c) 2000, 2006 Sun Microsystems, Inc.  
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice,
   this list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

3. Neither the name of the Linux Foundation nor the names of its contributors
   may be used to endorse or promote products derived from this software
   without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE
LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
POSSIBILITY OF SUCH DAMAGE.
