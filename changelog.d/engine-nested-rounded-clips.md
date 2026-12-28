### Changed

- `flui-engine`: a draw under several rounded clips, such as a picture in a rounded card in a rounded dialog, is cut by the one clip whose edge it meets. A coverage mask is left for draws that meet the edges of two, or that needed one under a single clip. A page of 24 such cards draws in 5 calls where it took 73.
