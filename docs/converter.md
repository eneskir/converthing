# How the converter behaves

What each conversion keeps, what it loses, and how that was measured.

## What is here

- `core/`: the converter (Rust). `core/src/pdf/` reads PDF and AI files, `core/src/cdr/` writes CorelDRAW drawings: the goal of v0.1. Procreate to PSD, the goal of v0.2, is there too. `core/src/media/` turns pictures, sound and video into each other through FFmpeg.
- `tether/`: makes sure that FFmpeg ends when the converter does, however it ends. It has unsafe code; `core/` forbids it.
- `shell/`: the parts that touch Windows. It watches folders and changes a file whose ending is changed by hand. Its calls to Windows are in `windows.rs`, the only file there with unsafe code.
- `app/`: the window. The page is in `app/src/`, the program around it in `app/src-tauri/`; `app/tools/window.mjs` works in the real window and checks it.
- `menu/`: the entry in the menu of the file explorer. It looks at names only; what it offers is written down from the converter when it is built. Windows shows it once the program is installed as a package.
- `bench/`: checks and the 3-day engine test. `cdr_check.py` checks our CDR files, `cdr_read.py` is its reader, separate from the writer. `run.py` runs an engine over a folder under an 8 GB memory limit, `judge.py` compares its PSDs with Procreate's own exports and gives the verdict, `psd_read.py` is the reader the judge uses, separate from both engines.

No design files go into this repository; `.gitignore` blocks them.

## What a file is

```
converter --what <file or folder>
```

Reads the first bytes, not the name: a HEIC picture named `photo.jpg` is told as «HEIC picture, usually named .heic». The kinds are listed in `core/src/kind.rs`.

A file with a wrong ending or none gets the right one in a copy: `--to` with the ending of what it is. The bytes stay the same. An ending the converter does not know counts as wrong only when no other program keeps its files in such bytes, so `settings.json` and `game.apk` are left alone. A program that is named like a document is told, not copied: with its own ending it would start.

## Pictures, sound and video

```
converter <file or folder> <output folder> --to <ending> [--overwrite]
```

`ffmpeg.exe` and `ffprobe.exe` have to lie beside the converter or on the PATH; the tests need them there too. Written: JPG, PNG, WebP, AVIF, GIF, TIFF, BMP, ICO, PDF; MP3, M4A, AAC, WAV, AIFF, FLAC, Ogg; MP4, MOV, MKV, WebM, AVI. HEIC, JPEG 2000 and the flat picture of a PSD or a Procreate drawing are read as well.

- What fits the new file is taken over as it is; only the rest is encoded again. HEVC in an MP4 becomes H.264, since Windows often cannot play HEVC.
- Pictures come out upright, with their colour profile and the camera's notes where the new kind has room for them. Where it has none, strong colours are led over to those of a screen first. Pictures with light brighter than white (HDR: PNG, AVIF and HEIC with PQ or HLG) become ordinary ones as videos do, along the curve of BT.2390 (`core/src/media/bright.rs`), and the report says so.
- Pictures and pages made for print (CMYK) look as their own colour profile says, or as on coated paper if they have none (`core/src/profile.rs`, `core/src/coated.icc`, which `bench/coated.py` makes). In a PDF the inks of a JPG, TIFF or PSD stay inks. FFmpeg and Windows would show them wrong, so the converter reads such pictures itself (`core/src/media/colours.rs`) and tells Windows what the inks of a page look like (`core/src/pdf/inks.rs`). Inks that are printed over each other (overprint) are not shown.
- Every TIFF and Photoshop file is read by one reader of our own (`core/src/media/raw.rs`): whole numbers of any length, fractions, tiles, Lab, tables, selections, half clear places, files over 4 GB (BigTIFF, PSB). `bench/test_dots.py` makes 96 of them and compares what comes out. Files with inks of their own (duotone, multichannel, spot channels) show them in their colours (`core/src/photoshop/inks.rs`), and a Photoshop file saved without its finished picture is put together from its layers. TIFFs may be packed with LZW, ZIP, ZSTD, LZMA, WebP, JPEG 2000 or LogLuv.
- A JPG goes into a PDF byte for byte, other photos as the finest JPG, everything else without loss. A page in black and white is packed as JBIG2: about half of what a fax takes for a scan, and less than a tenth for a page that a program drew, since each letter is kept only once (`core/src/pdf/jbig2_write.rs`). The page has the size the picture tells, or 96 dots an inch, and JPG, PNG, TIFF and BMP keep that size when they become each other. A photo whose camera only wrote its usual 72, and a picture without a size that would need more than A3, get as much of an A4 as their shape fills; every page of a TIFF becomes one.
- JPG is written by the converter itself (`core/src/media/jpeg.rs`), PNG is packed again by it without changing a dot (`core/src/media/png.rs`, `core/src/deflate.rs`, which packs PDFs as well), and a WebP gets its half-size colours from it, corrected so that thin coloured lines stay sharp (`core/src/media/halves.rs`). GIF is written by it too (`core/src/media/gif.rs`): every picture gets its own table of the colours nearest to what the eye sees (`core/src/media/few.rs`), only what changes is written, and a drawing with 256 colours or fewer comes back dot for dot. FFmpeg reads every picture with its exact arithmetic for colours, not the quick one it uses by itself.
- PDF and AI files become JPG, PNG and WebP at 300 dots an inch, drawn by Windows. One page is one file, several pages go into a folder of the document's name. An AI drawing stands on nothing in a PNG or WebP, a PDF page on white. A file that is renamed becomes its first page only.
- The first line says how many things were lost, the lines after it which. That a JPG or an MP3 is compressed is not told as a loss.
- A result in the folder of its originals never replaces a file there, not even with `--overwrite`.

A sound becomes a picture of its tones (`--wave`: of its loudness) and a picture becomes a sound. There and back gives the first file, byte for byte:

- The original travels in the result, in a piece that no program shows or plays (`core/src/inside/carriers.rs`).
- Where another program saved the picture again and left that out, the sound is taken from the lowest bits of its dots, which hold the original if it is small and an Opus copy if not (`core/src/media/grain.rs`).
- Where every dot changed, as in a JPG from a chat, the sound is made from what the picture shows (`core/src/media/score.rs`), and the result says so. A sound of more than a minute is drawn in lines, one for each minute.

Camera raw pictures (DNG, CR2, CR3, NEF, ARW, RAF, ORF, RW2 and more) are developed by LibRaw, with the white balance of the camera, and then made as bright and as colourful as the picture that the camera keeps beside them (`core/src/media/camera.rs`). A TIFF gets two bytes for each number. `dcraw_emu.exe`, `simple_dcraw.exe`, `raw-identify.exe` and `libraw.dll` have to lie in the folder `cameras` beside the converter, or in the one that `CONVERTHING_CAMERAS` names. `bench/test_cameras.py` makes its own.

JPEG XL is read by the crate `jxl` of the JPEG XL project and led on as a PNG (`core/src/media/jxl.rs`): still or moving, with its colour profile and the notes of the camera. It is not written.

Not tried: a picture from a real iPhone; the test builds one in the way phones cut theirs.

## Pictures out of videos, and videos out of pictures

```
converter film.mp4 <folder> --to jpg [--at 1:23.5]
converter film.mp4 <folder> --to png --every 10
converter film.mp4 <folder> --to jpg --sheet
converter film.mp4 <folder> --to webp --moving
converter song.mp3 <folder> --to mp4 [--picture cover.png] [--under 25MB]
converter show slides.mp4 <pictures or folder> [--each 4] [--sound song.mp3] [--under 25MB]
```

- Without a time the best still is looked for: sharp, not in a fade, neither black nor white.
- `--every 0` takes all pictures. `--sheet` puts small ones from all over the video on one picture, each with its time. `--sheet=20` puts twenty there.
- HDR and interlaced videos give stills that look right: no pale colours, no combs.
- A sound becomes a video with its cover, a picture of your own or bars that show how loud it is from beginning to end. Where the size is limited, nearly all of it goes to the sound, since a picture that stands still takes little.

## A part of a video or a sound

```
converter film.mp4 <folder> --part 0:12.4-0:38.1
converter song.mp3 <folder> --part 1:05- --to wav
```

- Picture and sound are copied where the file can begin there without a loss. Otherwise the video is compressed once more, and the report says so.
- A few pictures from before the beginning can stay in the file, unseen by players. The report says for how long.

## What a file tells beside what it shows

```
converter photo.jpg --traces
converter photo.jpg <folder> --remove place --remove author [--to png]
```

- `--traces` names what is there: place, author, camera, AI label and prompt, comments, tracked changes, earlier versions and more.
- Nothing goes unless it is named, one by one. All the rest stays as it was, and the original is never touched.
- The result is read again before it is kept. If something that was to go is still there, there is no result.
- A watermark that an AI maker wove into the dots of a picture is not looked for and stays.

## The result beside its original

`converter compare <original> <result> <folder>` writes both and their difference as pictures, and says how many dots differ.

## A way back

```
converter song.wav <folder> --to flac --recovery
converter recover song.flac.recovery [folder] [--with song.flac]
```

- The small file holds only what the result does not, and gives the original back byte for byte. It is made only when that has been tried and when it is small.
- It is not made together with `--remove`, since it would bring back what was taken out.

## Subtitles

```
converter film.srt <folder> --to vtt
converter film.mkv <folder> --to srt
converter film.mp4 <folder> --subtitles film.tr.srt --subtitles film.en.srt [--under 50MB]
```

- SRT, VTT, ASS, SUB and SBV become each other and plain text; SSA is read. The letters of old files are recognised, and wrong numbers and times are set right.
- Each track of a video becomes a file with its language in its name. Subtitles that are pictures (Blu-ray, DVD) are read as text. The report then says that letters may be wrong.
- Going into a video, they become tracks that a player can show or not; picture and sound are copied untouched.

## Archives

```
converter files.7z <folder> --unpack
converter files.rar <folder> --to zip [--password-from-input]
```

- Read: ZIP, 7z, TAR, GZ, BZ2, XZ and RAR since version 3, which code of our own unpacks (`core/src/packed/rar/`). Written: ZIP and 7z.
- Any part of an archive in parts opens all of it, and a part that is missing is named.
- A locked archive opens with its password alone. It is read from the standard input or typed into the window. It is neither kept nor guessed.
- Every file is held against its checksum. Nothing gets out of the folder, whatever its name says. An archive that is damaged leaves nothing behind.

## Reading text

```
converter <file or folder> <output folder> --to txt
converter <file or folder> <output folder> --searchable
```

`--to txt` writes the text of PDF and AI files and of pictures. What a file says as text is taken from it; scans, photos and text drawn as curves are read by Windows. `--searchable` makes a PDF that looks the same, with the read text unseen over the picture, so that it can be found and copied; pages that have text already stay as they are. A signed PDF is refused.

- Windows reads the languages that are installed in it. Another language is still read, with many wrong letters, and the report says so.
- Pages that lie on their side or upside down are read too. Columns come one after the other, the cells of a table with a tab between them.
- Not yet: text that runs from right to left comes out in the wrong order.

## Tables, data and texts

```
converter <file or folder> <output folder> --to <ending>
```

CSV, TSV, XLSX, ODS, JSON, XML, YAML and the tables in HTML and Markdown become each other; Markdown, HTML, TXT, DOCX, ODT, RTF and EPUB too, and books of the Kindle (MOBI, PRC, AZW, AZW3) become all of those. All of it is code of our own (`core/src/tables/`, `core/src/data/`, `core/src/writing/`). Where Word or Excel is installed, it still turns its own kinds into each other.

- Values stay what they are: `00420`, the digits of a card, `1-2` and `MARCH1` do not become numbers or days. A value is only a number or a day when its cell shows exactly the letters of the file again. A day that can be read in two ways stays text, and the report says so.
- Letters, separator, quotation marks and decimal sign of a CSV are found by looking.
- An XLSX remembers how its CSV or JSON was written, so the way back gives the same file. Tabs and spaces at the edge of a cell stay by way of HTML and Markdown too.
- XLSX, ODS and HTML keep the colours, the letters (bold, italic, underlined, struck out), the sides and the widths of the columns. `bench/test_tables.py` compares them cell by cell.
- A document that unpacks to more than 4 GB, or a file of more than 2 GB, is not opened.
- A Kindle book that its shop has locked is not opened, and the converter says so. A file that holds the older and the newer kind gives the newer one.
- Several sheets become a folder with a file for each. In JSON, several lists become several sheets.
- Pictures of a page or a text are taken from its own folder or below, never from the internet.

Markdown, HTML, TXT, EPUB and Kindle books become PDF, or pictures of their pages, without Office; DOCX, ODT and RTF do so where no Word is installed. The pages are set by the converter itself (`core/src/writing/paper/`), on A4:

- Links, bookmarks, notes at the foot of their page, tables that go on over pages with their head on each, code, lists, pictures, and marks that tell programs which read aloud what is a heading, a list or a table. Each file of an EPUB begins on a new page.
- The letters come from the fonts of Windows, and only those that are used go into the file. A letter that no font has is told.
- Text that runs from right to left is set and copied in its order. PDFium, which draws pages in some browsers, copies its words turned around, as it does from the PDF files of Word.
- Of the looks of a web page (CSS) only simple ones are taken over, such as bold, slanted and the side on which lines begin. Columns and places on the page are not.

Where Microsoft's Office is missing or does not manage a document, LibreOffice writes it (`core/src/suite.rs`), also the kinds of before 2007 (DOC, XLS, PPT). It stands in the folder `office` beside the program, or a person has installed it; `CONVERTHING_OFFICE` names another place, and with `CONVERTHING_OFFICE_FIRST` it comes before Microsoft's. Macros do not run, nothing is fetched from the internet, and changes that are marked in a text are accepted, as with Word. `bench/test_suite.py` tests it.

PDF, AI, EPS, PPTX and ODP become Markdown (`core/src/writing/pdf/`, `core/src/writing/slides/`):

- A tagged PDF says which part is what. Of the others the converter finds it out by looking: columns, headings, lists, tables with and without lines, quotations, code, notes, and drawings, which become pictures. What Word or a browser made of a known Markdown text comes back letter for letter (`bench/test_pdf_markdown.py`).
- Scans are read by Windows, on this computer. Headings, columns and tables are found there too, and the report says that letters may be wrong.
- Headers, footers and page numbers go. So does a table of contents whose headings are in the text, since there are no pages any more. The report tells both.
- Slides keep their titles, lists, tables, pictures, links and the notes of the speaker, in the order in which they are read.

PDF and AI become DOCX, ODT and RTF too, with their headings, lists, tables, pictures and columns of text as parts that can be edited.

## Mail, calendars, contacts and maps

EML, MSG, MBOX and the `winmail.dat` of Outlook become PDF, DOCX, HTML, text and Markdown, and what is attached to them can be taken out into a folder. ICS and VCF become tables and documents, and a table with days or names becomes an ICS or VCF (`core/src/mail/`). GPX, KML, KMZ and GeoJSON become each other and tables, and a table with places becomes a map (`core/src/maps/`). A picture that a mail only links to is not loaded for a PDF.

## Comics

CBZ, CBR, CB7 and CBT become PDF and pictures, and a PDF or an archive of pictures becomes a CBZ (`core/src/comic.rs`). The pictures go into the PDF as they are, without being packed again. Title, writer, bookmarks and the direction of reading of a `ComicInfo.xml` go into the PDF, and back.

## Bar codes and Data Matrix

```
converter <file> <output folder> --bars
converter <file> <output folder> --matrix
```

Reads EAN, UPC, Code 128, Code 39 and ITF codes out of pictures, as QR codes are, and draws a code from a text: that of goods for their numbers, else Code 128 (`core/src/qr/`). `--matrix` draws a Data Matrix code, and all of its sizes are read, also in photos. Codes are read in SVG, PDF and AI drawings without text as well.

## Read out

TXT, Markdown, HTML, EPUB, Kindle books, DOCX, ODT and RTF become MP3, M4A, WAV and other sounds, read out by the voices of Windows (`core/src/speech/`). The language of the text picks the voice; `--voice <name>` takes another one. Headings become chapters where the sound can have them.

The other way round, what is said in a sound or a video is written down as TXT, SRT, VTT and other subtitles, in about 100 languages, without a network. `--listen fast`, `accurate` (as without it) or `very-accurate` chooses the care. A video that has subtitles gives those unless `--listen` is there. whisper.cpp finds the words: `whisper-cli.exe` with its DLLs and the models `ggml-small-q5_1.bin`, `ggml-large-v3-turbo-q5_0.bin`, `ggml-large-v3-q5_0.bin` and `ggml-silero-v6.2.0.bin` have to lie in the folder `speech` beside the converter, or in the one that `CONVERTHING_SPEECH` names; `bench/test_heard.py` needs that too. The package for the Microsoft Store leaves `ggml-large-v3-q5_0.bin` out, as it alone would double the download; the window then does not offer `very-accurate`.

## Played notes

A MIDI file is played into every kind of sound, and into what a sound becomes: a picture, or a video. FluidSynth plays it with recorded instruments: `fluidsynth.exe`, `libfluidsynth-3.dll`, `sndfile.dll` and `MuseScore_General.sf3` have to lie in the folder `music` beside the converter, or in the one that `CONVERTHING_MUSIC` names. `bench/test_tunes.py` needs that too, and looks whether each note is heard at its height and at its time.

## Drawings

SVG, DXF, DWG, EMF and WMF are read into PDF, pictures and CorelDRAW files, and PDF, AI, EPS and PSD files are written as SVG, DXF and DWG (`core/src/svg/`, `core/src/dxf/`).

- An SVG looks as it does in a browser, with its patterns, masks, filters and styles. Layers stay layers.
- A DXF is read with its blocks, hatches, dimensions and letters, in the unit that it names. One that is written has true measures in millimetres, arcs as arcs, a layer for each layer, and each line only once, so that a machine does not cut it twice.
- A DWG of any version becomes a DXF first, or for good. One that is written is of the version of 2000, which every program opens, and is read again to see that all of it is there. LibreDWG does both: `dwg2dxf.exe`, `dxf2dwg.exe`, `libredwg-0.dll` and `libiconv-2.dll` have to lie in the folder `drawings` beside the converter, or in the one that `CONVERTHING_DRAWINGS` names. `bench/test_dwg.py` needs that too, and compares real drawings with the DXF of the same drawing in the folder that `CONVERTHING_DWG_SAMPLES` names.
- An EMF or a WMF, as Office and older programs exchange them, keeps its lines, areas, pictures and live text (`core/src/metafile/`). One that holds only EMF+ records is not read yet, and the program says so. `bench/test_metafiles.py` lets Windows record drawings and compares ours with what Windows shows.
- `bench/test_drawings.py` compares SVG drawings with what a browser shows.

A picture becomes a drawing too: SVG, DXF or CDR (`core/src/drawn_over/`). The forms are found much finer than a dot, by how far each one reaches into the dots at its edge, and each colour is a layer. `--colours <count>` keeps only so many. `bench/test_traced.py` knows the true forms and measures how far the drawing is off. In a DXF the background is left out. A photo becomes a drawing of up to 64 colours; in a CDR it stays a photo.

## 3D bodies

STL, OBJ, PLY, GLB, GLTF and 3MF become each other, and a picture (`core/src/body/`). Colours, pictures on the surface and measures stay where the other kind has room for them, and what it has no room for is told.

## Straight pages from photos

```
converter <photo or folder> <output folder> --straighten [--to jpg] [--searchable]
```

A sheet of paper that was photographed becomes a page seen from the front: its four corners are found, and it is turned until its text stands upright. A4 and US Letter get their exact shape, and A4 its size in the PDF. Scans that lean by up to 15 degrees are set right too.

- Only a sheet whose four sides can all be seen is taken out. When one of them is not certain, nothing is cut away, and the report says so. That happens on a table with a strong pattern.
- A sheet that is bent in one direction, such as a rolled letter or a page of an open book, is laid flat: its edges tell how it lies in space. Where the edges are not in the photo, the lines of text are set level by themselves; then nothing is cut away, and the sides keep the shape they had. Crumpled and folded paper keeps its creases.
- Pages of a PDF are not straightened.

## Fitting a size

```
converter <file or folder> <output folder> --under 20MB
converter <folder> <output folder> --all-under 20MB
```

A result never weighs more than was asked. `--all-under` shares the size among all files, for one e-mail; small files stay whole. A megabyte counts as 1,000,000 bytes, which also fits sites that count more in it.

In a PDF only the pictures get lighter: first they are packed better without changing a dot, and if that is enough nothing is lost; then their quality goes down, then they get fewer dots, not below 60 an inch on a sheet of paper. Text and lines stay as they are, and what Illustrator keeps in the file for editing goes first. A signed PDF is left alone, since any change breaks the signature. Scans in black and white become grey once that is lighter. A few rare kinds of pictures stay as they are, such as those with one colour marked as clear.

- A file that is small enough already is copied. JPG, PNG, WebP, AVIF, GIF, MP3, M4A, AAC and Ogg stay what they are, other pictures become JPG, videos MP4, other sound MP3; `--to` names another kind.
- A picture first gives up quality nobody notices, then size. A PNG that is too large is tried in fewer dots, in fewer colours (256 down to 16) and in both, and the one that looks most like the picture stays: mostly fewer dots for a photo, fewer colours for a drawing or a screenshot. A GIF first leaves out changes that nobody sees, then it gets smaller, and only a very small one shows fewer pictures a second. A video gets as many bits as fit, and fewer dots or pictures a second where that looks better; it is encoded in two passes, up to three times. What was given up is told.
- What cannot get that small is refused, with a size that would do.

The arithmetic for videos comes from videotosize (`LICENSES/videotosize.txt`).

## Look over a scan before it becomes a document

```
converter look letter.pdf [--language en]
converter letter.pdf --to docx [--language en] [--correct 0:12:3=285.50] [--same-lines]
```

`converter look` reads the pages of a PDF that are pictures and writes what it read as JSON: the languages that can be read
on this computer, and for each page its language, its font, its ruled lines and its words. A word has its line, its number in
that line, its place, and under `other` what it may say too when it was hard to read.

`--correct PAGE:LINE:WORD=TEXT` puts another text in the place of a word, with the numbers that `look` gave for the same
language; without a text the word is left out. `--same-lines` ends every line where the scan does. Without it the text flows
and is easier to edit.

## Suggest file names from content

```
converter name draft.md scan.pdf photo.jpg [--json]
```

Run `converter name` with one or more files. The command suggests names without renaming or writing any files.
With `--json`, you get one entry per input file. Each entry contains the input path (`input`), a `proposal` and an `error`.
A proposal includes the suggested `name` with its extension, the type of information used (`source`) and the values
that went into the name (`texts`). If the converter finds no reliable name, `proposal` is `null`. If the file could
not be read, `error` gives the reason. Otherwise `error` is `null`.
For example, a proposal based on a heading might be `{"name":"First Light.md","source":"heading","texts":["First Light"]}`.

The converter first checks the file's metadata for a document title, an artist and track title, or a photo's capture date.
Next it looks for a heading or a line in larger type. Scans use the text recognition languages installed in Windows.
As a last resort, the converter looks for date and invoice labels in English, Turkish, German, Spanish, French,
Portuguese or Chinese. Dates appear as `2026-03-14`. The converter omits dates such as `03/04/2026` unless the text
or its language tag makes the order clear. The 120-character limit includes the extension and any number added
to avoid a duplicate name. The converter checks the input folder and earlier suggestions for that folder.

## Apply folder rules once

```
converter tend rules.json [--json]
```

Save the following example as `rules.json`. The converter resolves relative paths from the folder containing that file.
This rule converts PNG and WebP images in `incoming` to JPG files in `incoming/small`. Each result can be at most 2 MB.
If the converter cannot meet the limit, it reports a failure for that image.

```json
{
  "memory": "processed.json",
  "rules": [
    {
      "folder": "incoming",
      "kinds": ["png", "webp"],
      "to": "jpg",
      "output": "incoming/small",
      "under": "2MB",
      "remove": ["place", "author"],
      "name": true,
      "enabled": true
    }
  ]
}
```

Use file extensions for the input formats (`kinds`) and the output format (`to`). The converter rejects unknown fields.
Four settings are optional.
- `under` limits the size of each result. By default there is no size limit.
- `remove` lists metadata to strip from the result. Use the names shown by `converter photo.jpg --traces`.
  By default the rule requests no removals.
- `name` defaults to `false`. Set it to `true` to use a name suggested by `converter name` when available.
  Otherwise the converter uses the original file name without its extension.
- `enabled` defaults to `true`. Set it to `false` to skip the rule.

`converter tend` runs once and exits. Originals stay untouched. If `photo.jpg` already exists, the converter tries
`photo (2).jpg`, then `photo (3).jpg` and so on. The converter checks each candidate's size and modification time
twice, at least 250 milliseconds apart. It skips files that change, cannot be opened or are still open for writing.
Run the command again to check skipped files. With `--json`, the command lists attempts with `input`, `output` and
`error`. If a conversion fails, the command processes the remaining files before returning a nonzero exit code.

Set `memory` to a file where the converter can save its history. Use the same memory file for all rules whose folders
overlap. For each rule and input path, the converter records the size and modification time at the last attempt,
even if conversion failed. The same rule skips that input until either value changes. Changing the rule's formats,
paths or conversion options counts as a new rule. A damaged memory file stops the run with an error. Deleting the memory
file allows earlier inputs and results to be converted again.

Before converting anything, the command lists the files directly in each input folder. It skips subfolders.
Each rule can process each file on that fixed list at most once per run. Before giving a result its final name,
the converter records the final path in the memory file. Later runs skip that path and any files inside a result
folder, even if you replace a result with an unrelated file. Other files in the destination remain eligible.
Even if one rule converts PNG to JPG and another converts JPG to PNG in the same folder, neither rule
can process the other's results.

## Without the window

```
converthing.exe <files>                  shows them in the window
converthing.exe --to jpg <files>         converts them beside their originals
converthing.exe --under 25MB <files>     makes them small
```

Work that lasts longer than a second shows a small window in the corner of the screen, which goes when all is done. It stays when a file could not be converted or a layer changed. While the large window is closed it also tells an ending that was written wrong.

A program that already runs takes the work over. What could not be converted is shown in its window.

## Pasting

```
converter paste <folder> --to png
converter paste <folder> --to txt
```

What was copied becomes a file in the folder: a picture in any kind the converter writes, a text as plain text, and copied files as that kind. In the explorer the same stands in the menu of a folder's empty space, once the program is installed as a package.

- A PNG is dot for dot what was copied, also where it is half clear (`core/src/pasted/dib.rs` reads every way in which Windows holds a picture).
- Nothing in the folder is replaced, and Ctrl+V stays as it is.
- The tests give the clipboard as a folder of files, so they never touch the real one.

## One PDF of many, and many of one

```
converter bind book.pdf cover.jpg text.pdf:2-,1 scan.pdf@90 [--under 10MB] [--straighten] [--searchable] [--overwrite]
converter split book.pdf <output folder> [--part 1-3 --part 4-] [--overwrite]
```

- Pages come in the order in which they are named: `:9-1` is backwards, `@90` turns to the right. Pictures are pages as well.
- `--straighten` and `--searchable` do what they do for a single photo; pages that have their text already stay as they are.
- Pages are carried over object by object, so nothing is drawn anew. Layers, links, the table of contents and form fields come along; fields of the same name in two files stay apart.
- What cannot come along is told: a signature, links to pages that are left out, attached files unless all pages of one file stay together and, when several files become one, scripts, the reading order for screen readers and print profiles that differ.
- An original never gives way to the result, not even with `--overwrite`.
- A PDF that its owner locked against changes, and that opens without a password, can be joined, turned and split. The result keeps the lock and all that it forbids; of several locked files, what any of them forbids.

## Blacking out words

```
converter black-out letter.pdf [covered.pdf] [--what names,emails] [--word "blue house"] [--place 2:10,5,30,4] [--json]
```

- Finds names, addresses, email addresses, phone numbers, account and ID numbers and dates, and covers all but the dates unless told otherwise. Without a second file it only tells what it found.
- The search is a proposal and misses some. It works with lists and forms of numbers (`core/src/hiding/find.rs`) and without any network, and would rather mark too much than too little.
- The new PDF is made of pictures of the pages, 300 dots an inch. So no word, remark, attached file or note about the author can stay behind the black.
- Before the file gets its name it is opened again: every page must be there, no word may be left in it, and every covered place must be black.
- Scans, turned pages and pictures are read by the text recognition of Windows.

## A photo for a form

```
converter photo.heic <output folder> --form "600x600 pixels, at most 240 KB, JPG"
```

Reads the rules as the form writes them, in English, Turkish, German, Spanish, French, Portuguese or Chinese: width and height in dots, millimetres or centimetres, the least and the most it may weigh, the kinds, the dots an inch. Every rule is measured on the finished file and told as kept. What was not understood is told too. The picture is cut from the middle, a little above it; the notes of where and when it was taken stay away. It does not look for a face, and rules about the background or the pose are not checked.

## A new ending

`shell/` watches folders that were chosen and are only on this computer. When somebody gives a file a new ending in the file explorer, the file becomes that kind; the original is kept and comes back with undo, or when the old ending is given back.

- It decides by what is inside the file, by the explorer being in front, by a key or a click just before, and by how many files changed at once. In doubt nothing happens (`decide.rs`).
- Every change is written down before it begins. After a power cut the next start finishes it or gives the file its old name back (`store.rs`).
- Folders of OneDrive, Dropbox and iCloud and network drives are refused. Not recognised yet: Google Drive.

Not checked: a rename by hand in the explorer; the tests rename by program with the signs of a hand switched on. It has no window yet; `shell/examples/rename.rs` runs it for the tests.

## AI and PDF to CorelDRAW

```
cargo build --release --manifest-path core/Cargo.toml
converter <file.ai, file.pdf or folder> <output folder> [--to <ending>] [--overwrite] [--text-as-curves]
python -X utf8 bench/cdr_draw.py --compare <folder of sources> <folder of CDRs> <folder for pictures>
```

Each file gives `<name>.cdr` and `<name>.report.json`, which lists what could not be carried over. The source is only read. `--to cdr` names the result; a file that cannot become that is refused with what it can become, and nothing is written. In a folder, files count by what they are, not by their names. An AI file is read from the PDF pages that Illustrator writes into it. Where it has none, because «Create PDF Compatible File» was off, or empty ones, the drawing comes from Illustrator's own data (`core/src/illustrator`); so do AI files from before version 9 and EPS files by Illustrator. Any other PostScript file is run as the program that it is (`core/src/postscript`). There a linked picture is only a name, and a font that is not on the computer is drawn with Arial; the report tells both.

`--without "<layer>"` leaves a layer out, once for each layer: the name as the report gives it. It works for Procreate files too.

Carried over: curves, flat colours, linear and round gradients, outlines with dashes, text lines with font, weight, slant and letter spacing, pictures, clipping (PowerClip), opacity, blend modes, layers with names, hidden and locked layers, groups with their names, the name of a spot colour on what it paints, pages of any size. Overprint is carried over for fills, outlines and text in spot inks, and in CMYK where the file keeps the inks below (`/OPM 1`); in gradients and other colours the report says that it is left out. Stamps and filled form fields come along, comments do not. Round gradients whose rings do not share one middle, gradient meshes, and what an opacity mask covers, become pictures; text with a gradient becomes curves, an outline with a gradient a filled shape. Patterns become the objects they repeat, or a picture when there are very many. Objects of one colour that overlap in a group with opacity are joined into one. Not yet: text that runs down the page; the report names it.

`--text-as-curves` writes all text as curves, for a printer who does not have the fonts. It looks right everywhere and cannot be edited as text. Text whose font is not inside the file stays text, and the report says so.

When two sources share a name, the results keep the ending: `logo.ai.cdr`, `logo.pdf.cdr`. A damaged file ends with a message; one that asks for more than any real drawing is cut off there, and the report says so (`pdf/limits.rs`).

`cdr_draw.py` draws the CDR from its records and compares it with the source, picture by picture.

## Photoshop files

`core/src/photoshop/` reads the layers of PSD and PSB files. In a CDR every layer stays one, with its name, order, opacity and blend mode, hidden or locked; groups stay groups, shapes become curves with their own fill. Masks, effects and text become part of a picture, and the report names each. An adjustment is written into the colours of the layers below it. A file saved without its finished picture is put together from its layers.

An AI file becomes a PDF with its pages taken over as they are: layers, inks and overprint stay.

`bench/psd_make.py` writes Photoshop files of every kind and shares no code with the converter; `test_layers.py` compares what comes out with `flatten.py`.

## Between the design programs

CDR, AI, EPS, PDF, SVG, DXF, DWG and PSD become each other by way of one drawing in memory (`core/src/vector.rs`), never by way of a second file. The PDF of a Photoshop file has its layers and live text; hidden layers are in it too, switched off.

- `core/src/cdr/read/` reads CorelDRAW files, the zipped ones and the older single ones (tried with versions 11 and 21): layers, groups, curves, crops, gradients, transparency, live text and pictures. In files before version 17 text is not read yet, and the report says so. Line spacing counts from the height of the font, not from its size; the box that the file keeps for each text settles it.
- `core/src/photoshop/lay/` writes PSD files at 300 dots an inch: layers and groups, shapes with their own fills and outlines, frames as vector masks, live text, and the merged picture beside them.
- `core/src/eps.rs` writes EPS files of PostScript level 3 with exact inks, smooth gradients and a preview. EPS has no transparency, so only the parts that show through something become pictures.
- `core/src/postscript/` runs PostScript and EPS files of any program and gives the pages as a PDF: text stays text in the fonts of the file (Type 1, TrueType, compact, drawn), pictures keep their dots, inks their names, gradients stay smooth. A program that never ends is stopped.
- `core/src/pdf/lay.rs` writes PDF files with layers and fonts. An `.ai` file is the same: Illustrator opens it as it opens a PDF, and the report says so.

`bench/test_design_files.py` turns a drawing into each of them and back; `bench/test_postscript.py` opens files made as other programs make them. Not tried yet: our PSD, EPS and AI files in Photoshop and Illustrator, our CDR files in the desktop CorelDRAW.

## CorelDRAW files

```
cargo run --offline --example test_drawings --manifest-path core/Cargo.toml -- <output folder>
python -I -X utf8 bench/cdr_check.py <output folder> --reference <a file CorelDRAW saved for version 17>
```

The first line writes ten drawings: the smallest one (a square and a line of text), one with every kind of shape and text, one each for linear gradients, round gradients, pictures, clips, transparency, letter spacing and faces, and an empty one. They are version 17 (CorelDRAW X7 of 2014), so that release and all later ones can open them.

CorelDRAW's web version opens all ten and shows them as they should be (23 December 2026). A drawing made from a layered PSD looks the same there, with names, groups, hidden and locked layers (26 December 2026). Not checked yet: the desktop versions, 2019 and later.

## Converting Procreate files

```
cargo build --release --manifest-path core/Cargo.toml
converter <file.procreate or folder> <output folder> [--overwrite]
```

Each file gives `<name>.psd` and `<name>.report.json`, which lists every layer that changes and why. The source is only read.

What was checked, on the five sample files of the Silicate project: every tile decodes, all 26 blend mode numbers match the names in the sample, and the layers drawn on top of each other match Procreate's own picture (`bench/flatten.py`: at most 0.06 % of the picture differs, up to 8 % lies under the next three modes and was not checked). Hue, Saturation and Darken look different in some places; the report says so.

Photoshop 2027 opens the sample with all 27 blend modes: layers, groups and the clipped layer are in place, and what it shows differs from Procreate's picture only in Hue, Saturation, Darken and Shade (1 % of the picture).

Not checked yet: canvas orientations 1 and 2, flipped canvases, clipped groups, files with text.

## Engine test

```
python -I -X utf8 bench/run.py <procreate folder> <output folder> -- <engine command>
python -I -X utf8 bench/judge.py <output folder> <Procreate PSD exports> verdict.json
```

An engine takes an input file and an output folder and writes `<name>.psd` and `<name>.report.json`.
The verdict stays "not decided" until 20 files with their exports were compared.

`flatten.py` needs no export: it draws the layers of a PSD and compares them with the flattened picture inside it.

Tests: `python -X utf8 -m unittest discover -s bench` (builds `core/` and `shell/` first) and `cargo test --manifest-path core/Cargo.toml`, the same for `shell/`
