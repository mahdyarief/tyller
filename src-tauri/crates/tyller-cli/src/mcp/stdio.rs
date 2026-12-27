use super::*;

pub(super) fn run_backend(mut backend: impl Backend) -> io::Result<()> {
    let (sender, receiver) = mpsc::channel();
    let _reader = std::thread::spawn(move || {
        let stdin = io::stdin();
        let mut reader = BufReader::new(stdin.lock());
        loop {
            match read_frame(&mut reader) {
                Ok(Frame::Eof) | Err(_) => break,
                Ok(frame) => {
                    if sender.send(frame).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let stdout = io::stdout();
    let mut writer = stdout.lock();
    serve(&mut backend, receiver, &mut writer)
}
