import { Player } from "./player";
import { Song } from "./song";

describe("Player", () => {
  let player: Player;
  let song: Song;

  beforeEach(() => {
    player = new Player();
    song = jasmine.createSpyObj<Song>("Song", ["persist"]);
  });

  it("plays a song", () => {
    player.play(song);
    expect(player.current).toBe(song);
    expect(player.isPlaying).withContext("after play").toBeTrue();
  });

  describe("when the song is paused", () => {
    beforeEach(() => {
      player.play(song);
      player.pause();
    });

    it("can go on", async () => {
      await expectAsync(player.resume()).toBeResolved();
    });

    it("remembers the song", () => {
      expect(player.current).toBe(song);
    });
  });
});
