### Fixed

- On the GLES and WebGL2 backends, a four-sample pass whose last draw was clipped resolved only the clip, and everything outside it kept what the image held before the pass. A resolving pass now ends with its scissor over the whole attachment.
