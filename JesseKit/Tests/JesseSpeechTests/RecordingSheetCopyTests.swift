import XCTest
@testable import JesseSpeech

/// The recording sheet's privacy sentence. A hosted speech engine is itself a model and
/// does receive the audio when it is picked, so "never goes to the AI model" contradicted
/// the engine section on the same sheet. The sentence names the assistant that answers.
final class RecordingSheetCopyTests: XCTestCase {
    func testTheFooterNamesTheAssistantNotAnyModel() {
        let text = RecordingLanguageSheet.footer
        XCTAssertTrue(text.contains("never goes to the assistant that answers you"))
        XCTAssertFalse(text.contains("AI model"))
    }
}
