// The Asciidoctor "Install on Windows" page is about installing Ruby, to then
// install its Ruby gem. This project is installed with Cargo instead (see
// `docs/modules/ROOT/pages/install.adoc`), so the page states no rule for it to
// satisfy and is tracked as non-normative. See `sdd/README.md`.

use crate::tests::sdd::*;

track_file!("ref/asciidoctor/docs/modules/install/pages/windows.adoc");

non_normative!(
    r#"
= Install on Windows

To install Asciidoctor on Windows, you can use Chocolatey or RubyInstaller.

== Chocolatey

When you already use https://chocolatey.org[Chocolatey^] on your machine, you can use:

 C:\> choco install ruby

Then follow the xref:ruby-packaging.adoc#gem-install[gem installation instructions].

== RubyInstaller

Or you use the https://rubyinstaller.org/downloads/[RubyInstaller^], download the package for your Windows Version and after the installation, then follow the xref:ruby-packaging.adoc#gem-install[gem installation instructions].
"#
);
