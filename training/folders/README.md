# The classifier of folders

`packaging/components/folders-siglip2.bin` chooses the folder of a picture: art, comics, memes,
photos, screenshots or other. It is a logistic regression over the 768 numbers that the picture
half of SigLIP 2 B/16 makes of a picture, 18 KB in all. The program runs SigLIP 2 anyway, so
choosing the folder takes no time of its own.

## Pictures

[sources.csv](sources.csv) lists the 2674 pictures it learned from, with the source, the license
and the author where they are known. The pictures themselves are not in the repository.

| Source | Pictures | What for |
|---|---|---|
| [danbooru2024-sfw](https://huggingface.co/datasets/deepghs/danbooru2024-sfw) | 815 | drawings, drawings with speech, comics, anime frames |
| [Wikimedia Commons](https://commons.wikimedia.org/) | 544 | old comics, Pepper&Carrot, screenshots, games, diagrams, instructions, film stills |
| [PD12M](https://huggingface.co/datasets/Spawning/PD12M) | 490 | photographs, paintings, posters |
| drawn by a script | 470 | posts, chats, text, quotes, news, captions over photographs |
| [memecap](https://huggingface.co/datasets/Leonardo6/memecap), [russian_memes](https://huggingface.co/datasets/SoulQrat/russian_memes) | 305 | memes |
| [RICO](https://huggingface.co/datasets/rootsautomation/RICO-WidgetCaptioning) | 50 | screens of programs for a phone |

What a script drew has its folder by construction, and so do the screens from RICO. The folder of
the rest was chosen by a large language model that looked at each picture and followed these rules:

- **art**: drawings, also with a line of speech or a sound;
- **comics**: a story in frames, manga pages, strips;
- **memes**: a joke with a caption over a frame or a photograph;
- **photos**: photographs and film stills;
- **screenshots**: screens, chats, pages of text, frames of games and of anime without a caption;
- **other**: news, quotes, instructions, diagrams, posters.

## Training

1. Get the pictures of `sources.csv` and write their paths into a file, one on a line, in the
   same order.
2. `cargo run --release -p likes-classifier --example features -- list.txt features.f32`
3. `python train.py features.f32` (numpy and scikit-learn) picks the strength of the
   regularization by cross-validation and writes the file.

In cross-validation it agrees with the labels on 91% of the pictures. On other pictures from
social networks it was right about 8 times out of 10. It is weakest at telling drawings
with speech from comics, and at the "other" folder.
